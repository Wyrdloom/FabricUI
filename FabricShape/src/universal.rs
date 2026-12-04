//! The Universal Shaping Engine, as HarfBuzz's (`hb-ot-shaper-use.cc`): the scripts with no
//! shaper of their own (Tibetan, Javanese, Balinese, Sinhala, Mongolian and some 80 more, and the
//! Indic scripts' `dev3`-style tags). Syllables found by its grammar (passing over CGJ, and ZWNJ
//! before a mark); reph and pre-base forms recorded as they form; then each syllable's reph moved
//! back to before its post-base glyphs and its pre-base vowels to the start, before the
//! topographical and presentation forms. Categories are HarfBuzz's (`syllabic_tables::USE`).

use crate::syllabic::{self, Ctx, GLOBAL_F, Machine, P, Pause, Plan, alt, is, opt, plus, seq, star};
use crate::{Glyph, LIGATED, SUBSTITUTED, Work};
use std::sync::OnceLock;

/// Categories (HarfBuzz's machine's numbers).
pub(crate) mod cat {
    pub const O: u8 = 0;
    pub const B: u8 = 1;
    pub const N: u8 = 4;
    pub const GB: u8 = 5;
    pub const CGJ: u8 = 6;
    pub const SUB: u8 = 11;
    pub const H: u8 = 12;
    pub const HN: u8 = 13;
    pub const ZWNJ: u8 = 14;
    pub const R: u8 = 18;
    pub const CS: u8 = 43;
    pub const IS: u8 = 44;
    pub const SK: u8 = 48;
    pub const G: u8 = 49;
    pub const J: u8 = 50;
    pub const SB: u8 = 51;
    pub const SE: u8 = 52;
    pub const HVM: u8 = 53;
    pub const HM: u8 = 54;
    pub const HR: u8 = 55;
    pub const RK: u8 = 56;
    pub const FABV: u8 = 24;
    pub const FBLW: u8 = 25;
    pub const FPST: u8 = 26;
    pub const MABV: u8 = 27;
    pub const MBLW: u8 = 28;
    pub const MPST: u8 = 29;
    pub const MPRE: u8 = 30;
    pub const CMABV: u8 = 31;
    pub const CMBLW: u8 = 32;
    pub const VABV: u8 = 33;
    pub const VBLW: u8 = 34;
    pub const VPST: u8 = 35;
    pub const VPRE: u8 = 22;
    pub const VMABV: u8 = 37;
    pub const VMBLW: u8 = 38;
    pub const VMPST: u8 = 39;
    pub const VMPRE: u8 = 23;
    pub const SMABV: u8 = 41;
    pub const SMBLW: u8 = 42;
    pub const FMABV: u8 = 45;
    pub const FMBLW: u8 = 46;
    pub const FMPST: u8 = 47;
}

// Syllable kinds
const VIRAMA_TERMINATED: u8 = 0;
const SAKOT_TERMINATED: u8 = 1;
const STANDARD: u8 = 2;
const NUMBER_JOINER_TERMINATED: u8 = 3;
const NUMERAL: u8 = 4;
const SYMBOL: u8 = 5;
const HIEROGLYPH: u8 = 6;
const BROKEN: u8 = 7;
const NON_CLUSTER: u8 = 8;

pub(crate) const RPHF: u32 = crate::indic::RPHF;
/// The topographical forms (the same bits as Arabic's forms).
const ISOL: u32 = 1 << 1;
const FINA: u32 = 1 << 2;
const MEDI: u32 = 1 << 3;
const INIT: u32 = 1 << 4;

fn machine() -> &'static Machine {
    static M: OnceLock<Machine> = OnceLock::new();
    M.get_or_init(|| {
        use cat::*;
        let h = || is(&[H, HVM, IS, SK]);
        let consonant_modifiers = || seq(vec![star(is(&[CMABV])), star(is(&[CMBLW])), star(seq(vec![alt(vec![seq(vec![h(), is(&[B])]), is(&[SUB])]), star(is(&[CMABV])), star(is(&[CMBLW]))]))]);
        let medial_consonants = || seq(vec![opt(is(&[MPRE])), opt(is(&[MABV])), opt(is(&[MBLW])), opt(is(&[MPST]))]);
        let dependent_vowels = || alt(vec![seq(vec![star(is(&[VPRE])), star(is(&[VABV])), star(is(&[VBLW])), star(is(&[VPST]))]), is(&[H])]);
        let vowel_modifiers = || seq(vec![opt(is(&[HVM])), star(is(&[VMPRE])), star(is(&[VMABV])), star(is(&[VMBLW])), star(is(&[VMPST]))]);
        let final_consonants = || seq(vec![star(is(&[FABV])), star(is(&[FBLW])), star(is(&[FPST]))]);
        let final_modifiers = || alt(vec![seq(vec![star(is(&[FMABV])), star(is(&[FMBLW]))]), opt(is(&[FMPST]))]);
        let start = || seq(vec![opt(is(&[R, CS])), is(&[B, GB])]);
        let middle = || seq(vec![consonant_modifiers(), medial_consonants(), dependent_vowels(), vowel_modifiers(), star(seq(vec![is(&[SK]), is(&[B])]))]);
        let complex_tail = || seq(vec![middle(), final_consonants(), final_modifiers()]);
        let number_joiner_tail = || seq(vec![star(seq(vec![is(&[HN]), is(&[N])])), is(&[HN])]);
        let numeral_tail = || plus(seq(vec![is(&[HN]), is(&[N])]));
        let symbol_tail = || alt(vec![seq(vec![plus(is(&[SMABV])), star(is(&[SMBLW]))]), plus(is(&[SMBLW]))]);
        let virama_tail = || seq(vec![consonant_modifiers(), is(&[IS, RK])]);
        let sakot_tail = || seq(vec![middle(), is(&[SK])]);
        let tail = || alt(vec![complex_tail(), sakot_tail(), symbol_tail(), virama_tail()]);
        let zwnj = || opt(is(&[ZWNJ]));
        let virama_terminated = seq(vec![start(), virama_tail(), zwnj()]);
        let sakot_terminated = seq(vec![start(), sakot_tail(), zwnj()]);
        let standard = seq(vec![start(), complex_tail(), zwnj()]);
        let number_joiner = seq(vec![is(&[N]), number_joiner_tail(), zwnj()]);
        let numeral = seq(vec![is(&[N]), opt(numeral_tail()), zwnj()]);
        let symbol = seq(vec![is(&[O, GB, SB]), opt(tail()), zwnj()]);
        let g = || seq(vec![is(&[G]), opt(is(&[HR])), opt(is(&[HM])), star(is(&[SE]))]);
        let hieroglyph = seq(vec![star(is(&[SB])), g(), star(seq(vec![is(&[J]), star(is(&[SB])), opt(g())])), zwnj()]);
        let broken = seq(vec![opt(is(&[R])), alt(vec![tail(), number_joiner_tail(), numeral_tail()]), zwnj()]);
        Machine::new(vec![
            (virama_terminated, VIRAMA_TERMINATED),
            (sakot_terminated, SAKOT_TERMINATED),
            (standard, STANDARD),
            (number_joiner, NUMBER_JOINER_TERMINATED),
            (numeral, NUMERAL),
            (symbol, SYMBOL),
            (hieroglyph, HIEROGLYPH),
            (is(&[FMPST]), NON_CLUSTER),
            (broken, BROKEN),
            (P::Any, NON_CLUSTER),
        ])
    })
}

/// The Universal shaper's plan (`collect_features_use`, and the features HarfBuzz adds for every
/// script).
pub(crate) fn plan() -> Plan {
    let mut p = Plan::default();
    let ps = GLOBAL_F.per_syllable();
    p.pause(Some(Pause::Syllables));
    p.add(b"locl", ps, 0);
    p.add(b"ccmp", ps, 0);
    p.add(b"nukt", ps, 0);
    p.add(b"akhn", ps.manual_zwj(), 0);
    p.pause(Some(Pause::ClearSubstituted));
    p.add(b"rphf", ps.manual_zwj().local(), RPHF);
    p.pause(Some(Pause::UseRphf));
    p.pause(Some(Pause::ClearSubstituted));
    p.add(b"pref", ps.manual_zwj(), 0);
    p.pause(Some(Pause::UsePref));
    for tag in [b"rkrf", b"abvf", b"blwf", b"half", b"pstf", b"vatu", b"cjct"] {
        p.add(tag, ps.manual_zwj(), 0);
    }
    p.pause(Some(Pause::UseReorder));
    p.pause(None);
    for (tag, mask) in [(b"isol", ISOL), (b"init", INIT), (b"medi", MEDI), (b"fina", FINA)] {
        p.add(tag, GLOBAL_F.local(), mask);
    }
    p.pause(None);
    for tag in [b"abvs", b"blws", b"haln", b"pres", b"psts"] {
        p.add(tag, GLOBAL_F.manual_zwj(), 0);
    }
    crate::syllabic_common_features(&mut p, true);
    p
}

/// Syllables found, passing over CGJ (and ZWNJ before a mark, CGJ passed over); what's passed
/// over belongs to the syllable before it. Then the masks: `rphf` for the glyphs that may form
/// reph, and (for scripts whose letters don't join as Arabic's do) each syllable's
/// topographical form from its neighbours.
pub(crate) fn setup_syllables(glyphs: &mut [Glyph], rphf: bool, topographical: bool, work: &Work) {
    let n = glyphs.len();
    let kept: Vec<usize> = (0..n)
        .filter(|&i| glyphs[i].category != cat::CGJ)
        .filter(|&i| glyphs[i].category != cat::ZWNJ || !(i + 1..n).find(|&k| glyphs[k].category != cat::CGJ).is_some_and(|k| glyphs[k].unicode_mark))
        .collect();
    let cats: Vec<u8> = kept.iter().map(|&i| glyphs[i].category).collect();
    let found: Vec<(usize, usize, u8)> = machine()
        .syllables(&cats, work)
        .into_iter()
        .map(|(s, e, kind)| (kept[s], kept.get(e).copied().unwrap_or(n), kind))
        .collect();
    syllabic::number(glyphs, &found);

    if rphf {
        for (start, end) in syllabic::syllables(glyphs) {
            let limit = if glyphs[start].category == cat::R { 1 } else { 3.min(end - start) };
            for g in &mut glyphs[start..start + limit] {
                g.mask |= RPHF;
            }
        }
    }
    if topographical {
        let all = ISOL | INIT | MEDI | FINA;
        let (mut last_start, mut last_form) = (0, 0u32);
        for (start, end) in syllabic::syllables(glyphs) {
            match glyphs[start].syllable & 0x0f {
                HIEROGLYPH | NON_CLUSTER => last_form = 0,
                _ => {
                    let join = last_form == FINA || last_form == ISOL;
                    if join {
                        last_form = if last_form == FINA { MEDI } else { INIT };
                        for g in &mut glyphs[last_start..start] {
                            g.mask = (g.mask & !all) | last_form;
                        }
                    }
                    last_form = if join { FINA } else { ISOL };
                    for g in &mut glyphs[start..end] {
                        g.mask = (g.mask & !all) | last_form;
                    }
                }
            }
            last_start = start;
        }
    }
}

/// A reph substituted is a reph (`R`) from here on.
pub(crate) fn record_rphf(glyphs: &mut [Glyph], rphf: bool) {
    if !rphf {
        return;
    }
    for (start, end) in syllabic::syllables(glyphs) {
        for g in glyphs[start..end].iter_mut().take_while(|g| g.mask & RPHF != 0) {
            if g.props & SUBSTITUTED != 0 {
                g.category = cat::R;
                break;
            }
        }
    }
}

/// A pre-base form substituted behaves as a pre-base vowel (`VPre`).
pub(crate) fn record_pref(glyphs: &mut [Glyph]) {
    for (start, end) in syllabic::syllables(glyphs) {
        if let Some(g) = glyphs[start..end].iter_mut().find(|g| g.props & SUBSTITUTED != 0) {
            g.category = cat::VPRE;
        }
    }
}

pub(crate) fn clear_substituted(glyphs: &mut [Glyph]) {
    for g in glyphs {
        g.props &= !SUBSTITUTED;
    }
}

fn is_halant(g: &Glyph) -> bool {
    matches!(g.category, cat::H | cat::HVM | cat::IS) && g.props & LIGATED == 0
}

const POST_BASE: u64 = {
    use cat::*;
    1 << FABV | 1 << FBLW | 1 << FPST | 1 << FMABV | 1 << FMBLW | 1 << FMPST | 1 << MABV | 1 << MBLW | 1 << MPST | 1 << MPRE | 1 << VABV | 1 << VBLW | 1 << VPST | 1 << VPRE | 1 << VMABV | 1 << VMBLW | 1 << VMPST | 1 << VMPRE
};

pub(crate) fn reorder(ctx: &Ctx, glyphs: &mut Vec<Glyph>) {
    syllabic::insert_dotted_circles(glyphs, ctx.font, BROKEN, cat::B, Some(cat::R), None);
    let work = ctx.work;
    for (start, end) in syllabic::syllables(glyphs) {
        if !matches!(glyphs[start].syllable & 0x0f, VIRAMA_TERMINATED | SAKOT_TERMINATED | STANDARD | SYMBOL | BROKEN) {
            continue;
        }
        let info = &mut glyphs[..];
        // A reph goes forward, to before the first post-base glyph (or the end)
        if info[start].category == cat::R && end - start > 1 {
            for i in start + 1..end {
                let post = (1u64 << info[i].category.min(63)) & POST_BASE != 0 || is_halant(&info[i]);
                if post || i == end - 1 {
                    let i = if post { i - 1 } else { i };
                    syllabic::merge_clusters(info, start, i + 1, work);
                    work.spend(i - start);
                    info[start..=i].rotate_left(1);
                    break;
                }
            }
        }
        // Pre-base vowels go back, to after the last halant (or the start)
        let mut j = start;
        for i in start..end {
            if is_halant(&info[i]) {
                j = i + 1;
            } else if matches!(info[i].category, cat::VPRE | cat::VMPRE) && info[i].lig_comp() == 0 && j < i {
                syllabic::merge_clusters(info, j, i + 1, work);
                work.spend(i - j);
                info[j..=i].rotate_right(1);
            }
        }
    }
}

/// The Universal shaper's compositions: never onto a mark, so split vowels stay split.
pub(crate) fn compose(a: char, b: char) -> Option<char> {
    if fabric_unicode::is_mark(a) {
        return None;
    }
    fabric_unicode::compose(a, b)
}

#[cfg(test)]
mod tests {
    use crate::testing::{one_for_one, one_ligature, shaped, shaped_classed, words};

    // (Checked against HarfBuzz 15)
    #[test]
    fn a_glyph_pref_substituted_goes_before_the_base_with_the_vowels_drawn_before() {
        // Ka (1), cakra (2, `pref` makes it 12), taling (3)
        let java = [(0xA98F, 1), (0xA9BF, 2), (0xA9BA, 3), (0x25CC, 4)];
        let pref = |text: &str| shaped(b"java", b"java", &java, text, &[(b"pref", &[0])], &[(1, 0, vec![one_for_one(2, 12)])]);
        assert_eq!(pref("\u{A98F}\u{A9BF}"), vec![(12, 0), (1, 0)]);
        assert_eq!(pref("\u{A98F}\u{A9BF}\u{A9BA}"), vec![(3, 0), (12, 0), (1, 0)]);
        // Not substituted, it stays after it
        assert_eq!(shaped(b"java", b"java", &java, "\u{A98F}\u{A9BF}", &[], &[]), vec![(1, 0), (2, 1)]);
    }

    // (Checked against HarfBuzz 15)
    #[test]
    fn a_repha_rphf_made_goes_after_the_syllables_base_and_marks() {
        // Balinese Ra (1) and adeg adeg (2) make a repha (20); Ka (3), tedung (4), ulu (6)
        let bali = [(0x1B2D, 1), (0x1B44, 2), (0x1B13, 3), (0x1B35, 4), (0x25CC, 5), (0x1B36, 6)];
        let rphf = |text: &str| shaped(b"bali", b"bali", &bali, text, &[(b"rphf", &[0])], &[(4, 0, vec![one_ligature(1, &[2], 20)])]);
        assert_eq!(rphf("\u{1B2D}\u{1B44}\u{1B13}"), vec![(3, 0), (20, 0)]);
        assert_eq!(rphf("\u{1B2D}\u{1B44}\u{1B13}\u{1B35}"), vec![(3, 0), (20, 0), (4, 3)]);
        assert_eq!(rphf("\u{1B2D}\u{1B44}\u{1B13}\u{1B36}"), vec![(3, 0), (20, 0), (6, 3)]);
    }

    // (Checked against HarfBuzz 15)
    #[test]
    fn only_a_glyph_rphf_itself_substituted_is_a_repha() {
        // `locl` makes Ra 11; `rphf` makes 11 and adeg adeg a repha, or (when it doesn't
        // apply) nothing: the Ra substituted before `rphf` isn't taken for a repha then
        let bali = [(0x1B2D, 1), (0x1B44, 2), (0x1B13, 3), (0x25CC, 5)];
        let staged = |rphf_first: u16| shaped(b"bali", b"bali", &bali, "\u{1B2D}\u{1B44}\u{1B13}", &[(b"locl", &[0]), (b"rphf", &[1])], &[(1, 0, vec![one_for_one(1, 11)]), (4, 0, vec![one_ligature(rphf_first, &[2], 20)])]);
        assert_eq!(staged(11), vec![(3, 0), (20, 0)]);
        assert_eq!(staged(30), vec![(11, 0), (2, 1), (3, 2)]);
    }

    // (Checked against HarfBuzz 15)
    #[test]
    fn a_javanese_vowel_drawn_before_its_consonant_goes_before_it_and_a_lone_mark_on_a_dotted_circle() {
        // The dotted circle, Ka, vowel sign suku and vowel sign taling
        let java = [(0x25CC, 4), (0xA98F, 1), (0xA9B8, 3), (0xA9BA, 2)];
        assert_eq!(shaped(b"java", b"java", &java, "\u{A98F}\u{A9BA}", &[], &[]), vec![(2, 0), (1, 0)]);
        assert_eq!(shaped(b"java", b"java", &java, "\u{A9B8}", &[], &[]), vec![(4, 0), (3, 0)]);
    }

    // (Checked against HarfBuzz 15)
    #[test]
    fn a_vowel_drawn_before_its_consonant_stays_where_a_ligature_formed_around_it_left_it() {
        // Ka (1) and layar (5) become 6 in `akhn`, passing over taling (2), a mark to GDEF: the
        // taling is on the ligature's first letter, which HarfBuzz numbers 1, so it isn't
        // moved before the syllable (it was, when the first letter was numbered 0)
        let java = [(0x25CC, 4), (0xA98F, 1), (0xA9BA, 2), (0xA982, 5)];
        let ka_layar = words(&[1, 8, 1, 14, 1, 1, 1, 1, 4, 6, 2, 5]);
        let classes = [(1, 1), (2, 3), (5, 1), (6, 2)];
        assert_eq!(shaped_classed(b"java", b"java", &java, &classes, "\u{A98F}\u{A9BA}\u{A982}", &[(b"akhn", &[0])], &[(4, 0x08, vec![ka_layar])]), vec![(6, 0), (2, 0)]);
    }
}
