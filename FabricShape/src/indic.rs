//! The Indic shaper (Devanagari, Bengali, Gurmukhi, Gujarati, Oriya, Tamil, Telugu, Kannada and
//! Malayalam), as HarfBuzz's: syllables found by its grammar; each syllable's base consonant,
//! reph and pre-base matras found and the syllable put in visual order before the basic forms
//! (`nukt` to `cjct`, one stage each), with the masks that limit them; then, from what those
//! formed, matras, reph and pre-base forms moved into place before the presentation forms.
//! Categories and positions are HarfBuzz's (`syllabic_tables::INDIC`), and so is the logic,
//! step by step, from `hb-ot-shaper-indic.cc`.

use crate::syllabic::{self, Ctx, Flags, GLOBAL_F, Machine, P, Pause, Plan, alt, is, opt, seq, star};
use crate::{Glyph, LIGATED, MULTIPLIED, SUBSTITUTED, Tag, Work};
use std::sync::OnceLock;

/// Categories (HarfBuzz's machine's numbers; Khmer's and Myanmar's share them).
#[allow(dead_code, reason = "the whole numbering the generated tables use, named where the shaper doesn't")]
pub(crate) mod cat {
    pub const X: u8 = 0;
    pub const C: u8 = 1;
    pub const V: u8 = 2;
    pub const N: u8 = 3;
    pub const H: u8 = 4;
    pub const ZWNJ: u8 = 5;
    pub const ZWJ: u8 = 6;
    pub const M: u8 = 7;
    pub const SM: u8 = 8;
    pub const A: u8 = 9;
    pub const PLACEHOLDER: u8 = 10;
    pub const DOTTEDCIRCLE: u8 = 11;
    pub const RS: u8 = 12;
    pub const MPST: u8 = 13;
    pub const REPHA: u8 = 14;
    pub const RA: u8 = 15;
    pub const CM: u8 = 16;
    pub const SYMBOL: u8 = 17;
    pub const CS: u8 = 18;
    pub const VABV: u8 = 20;
    pub const VBLW: u8 = 21;
    pub const VPRE: u8 = 22;
    pub const VPST: u8 = 23;
    pub const ROBATIC: u8 = 25;
    pub const XGROUP: u8 = 26;
    pub const YGROUP: u8 = 27;
    pub const AS: u8 = 32;
    pub const MH: u8 = 35;
    pub const MR: u8 = 36;
    pub const MW: u8 = 37;
    pub const MY: u8 = 38;
    pub const PT: u8 = 39;
    pub const VS: u8 = 40;
    pub const ML: u8 = 41;
    pub const SMPST: u8 = 57;
}

/// Positions in a syllable, left to right.
#[allow(dead_code, reason = "the whole numbering the generated tables use, named where the shaper doesn't")]
pub(crate) mod pos {
    pub const START: u8 = 0;
    pub const RA_TO_BECOME_REPH: u8 = 1;
    pub const PRE_M: u8 = 2;
    pub const PRE_C: u8 = 3;
    pub const BASE_C: u8 = 4;
    pub const AFTER_MAIN: u8 = 5;
    pub const BEFORE_SUB: u8 = 7;
    pub const BELOW_C: u8 = 8;
    pub const AFTER_SUB: u8 = 9;
    pub const BEFORE_POST: u8 = 10;
    pub const POST_C: u8 = 11;
    pub const AFTER_POST: u8 = 12;
    pub const SMVD: u8 = 13;
    pub const END: u8 = 14;
}

// Syllable kinds
const CONSONANT: u8 = 0;
const VOWEL: u8 = 1;
const STANDALONE: u8 = 2;
const SYMBOL_CLUSTER: u8 = 3;
pub(crate) const BROKEN: u8 = 4;
const NON_INDIC: u8 = 5;

/// The feature masks this shaper sets (bits of their own, above Arabic's forms).
pub(crate) const RPHF: u32 = 1 << 8;
pub(crate) const PREF: u32 = 1 << 9;
pub(crate) const BLWF: u32 = 1 << 10;
pub(crate) const ABVF: u32 = 1 << 11;
pub(crate) const HALF: u32 = 1 << 12;
pub(crate) const PSTF: u32 = 1 << 13;
pub(crate) const INIT: u32 = 1 << 14;

fn flag(c: u8) -> u64 {
    if c < 64 { 1 << c } else { 0 }
}

/// Whether `g` is of one of the categories in `flags`: never once it ligated.
pub(crate) fn is_one_of(g: &Glyph, flags: u64) -> bool {
    g.props & LIGATED == 0 && flag(g.category) & flags != 0
}

const CONSONANTS: u64 = 1 << cat::C | 1 << cat::CS | 1 << cat::RA | 1 << cat::CM | 1 << cat::V | 1 << cat::PLACEHOLDER | 1 << cat::DOTTEDCIRCLE;
const JOINERS: u64 = 1 << cat::ZWJ | 1 << cat::ZWNJ;

fn is_consonant(g: &Glyph) -> bool {
    is_one_of(g, CONSONANTS)
}
fn is_joiner(g: &Glyph) -> bool {
    is_one_of(g, JOINERS)
}
fn is_halant(g: &Glyph) -> bool {
    is_one_of(g, flag(cat::H))
}

fn machine() -> &'static Machine {
    static M: OnceLock<Machine> = OnceLock::new();
    M.get_or_init(|| {
        use cat::*;
        let c = || is(&[C, RA]);
        let n = || seq(vec![opt(seq(vec![opt(is(&[ZWNJ])), is(&[RS])])), opt(seq(vec![is(&[N]), opt(is(&[N]))]))]);
        let z = || is(&[ZWJ, ZWNJ]);
        let reph = || alt(vec![seq(vec![is(&[RA]), is(&[H])]), is(&[REPHA])]);
        let sm = || is(&[SM, SMPST]);
        let cn = || seq(vec![c(), opt(is(&[ZWJ])), opt(n())]);
        let symbol = || seq(vec![is(&[SYMBOL]), opt(is(&[N]))]);
        let matra_group = || seq(vec![star(z()), alt(vec![is(&[M]), seq(vec![opt(sm()), is(&[MPST])])]), opt(is(&[N])), opt(is(&[H]))]);
        let syllable_tail = || seq(vec![opt(seq(vec![opt(z()), sm(), opt(sm()), opt(is(&[ZWNJ]))])), star(is(&[A]))]);
        let halant_group = || seq(vec![opt(z()), is(&[H]), opt(seq(vec![is(&[ZWJ]), opt(is(&[N]))]))]);
        let final_halant_group = || alt(vec![halant_group(), seq(vec![is(&[H]), is(&[ZWNJ])])]);
        let medial_group = || opt(is(&[CM]));
        let halant_or_matra_group = || alt(vec![final_halant_group(), star(matra_group())]);
        let complex_syllable_tail = || seq(vec![star(seq(vec![halant_group(), cn()])), medial_group(), halant_or_matra_group(), syllable_tail()]);
        let consonant_syllable = seq(vec![opt(is(&[REPHA, CS])), cn(), complex_syllable_tail()]);
        let vowel_syllable = seq(vec![opt(reph()), is(&[V]), opt(n()), alt(vec![is(&[ZWJ]), complex_syllable_tail()])]);
        let standalone = seq(vec![alt(vec![seq(vec![opt(is(&[REPHA, CS])), is(&[PLACEHOLDER])]), seq(vec![opt(reph()), is(&[DOTTEDCIRCLE])])]), opt(n()), complex_syllable_tail()]);
        let symbol_cluster = seq(vec![symbol(), syllable_tail()]);
        let broken = seq(vec![opt(reph()), opt(n()), complex_syllable_tail()]);
        Machine::new(vec![(consonant_syllable, CONSONANT), (vowel_syllable, VOWEL), (standalone, STANDALONE), (symbol_cluster, SYMBOL_CLUSTER), (is(&[SMPST]), NON_INDIC), (broken, BROKEN), (P::Any, NON_INDIC)])
    })
}

#[derive(Clone, Copy, PartialEq)]
enum RephMode {
    Implicit,
    Explicit,
    LogRepha,
}

/// A script's configuration (HarfBuzz's `indic_configs`): whether it has old-spec tags, its
/// virama, where reph goes, how it's formed, and whether below-base forms apply before the base.
struct Config {
    has_old_spec: bool,
    virama: char,
    reph_pos: u8,
    reph_mode: RephMode,
    blwf_pre_and_post: bool,
}

fn config(script: Tag) -> Config {
    let c = |has_old_spec, virama, reph_pos, reph_mode, blwf_pre_and_post| Config { has_old_spec, virama, reph_pos, reph_mode, blwf_pre_and_post };
    use RephMode::*;
    match &script {
        b"deva" => c(true, '\u{094D}', pos::BEFORE_POST, Implicit, true),
        b"beng" => c(true, '\u{09CD}', pos::AFTER_SUB, Implicit, true),
        b"guru" => c(true, '\u{0A4D}', pos::BEFORE_SUB, Implicit, true),
        b"gujr" => c(true, '\u{0ACD}', pos::BEFORE_POST, Implicit, true),
        b"orya" => c(true, '\u{0B4D}', pos::AFTER_MAIN, Implicit, true),
        b"taml" => c(true, '\u{0BCD}', pos::AFTER_POST, Implicit, true),
        b"telu" => c(true, '\u{0C4D}', pos::AFTER_POST, Explicit, false),
        b"knda" => c(true, '\u{0CCD}', pos::AFTER_POST, Implicit, false),
        b"mlym" => c(true, '\u{0D4D}', pos::AFTER_MAIN, LogRepha, true),
        _ => c(false, '\0', pos::BEFORE_POST, Implicit, true),
    }
}

/// The shaper's plan for `script`: its stages and pauses (`collect_features_indic` and the
/// features HarfBuzz adds for every script, `liga` left out).
pub(crate) fn plan() -> Plan {
    let mut p = Plan::default();
    let ps = GLOBAL_F.per_syllable();
    p.pause(Some(Pause::Syllables));
    p.add(b"locl", ps, 0);
    p.add(b"ccmp", ps, 0);
    p.pause(Some(Pause::IndicInitial));
    let basic: [(&[u8; 4], Flags, u32); 11] = [
        (b"nukt", ps.manual_joiners(), 0),
        (b"akhn", ps.manual_joiners(), 0),
        (b"rphf", ps.manual_joiners().local(), RPHF),
        (b"rkrf", ps.manual_joiners(), 0),
        (b"pref", ps.manual_joiners().local(), PREF),
        (b"blwf", ps.manual_joiners().local(), BLWF),
        (b"abvf", ps.manual_joiners().local(), ABVF),
        (b"half", ps.manual_joiners().local(), HALF),
        (b"pstf", ps.manual_joiners().local(), PSTF),
        (b"vatu", ps.manual_joiners(), 0),
        (b"cjct", ps.manual_joiners(), 0),
    ];
    for (tag, f, mask) in basic {
        p.add(tag, f, mask);
        p.pause(None);
    }
    p.pause(Some(Pause::IndicFinal));
    p.add(b"init", ps.manual_joiners().local(), INIT);
    for tag in [b"pres", b"abvs", b"blws", b"psts", b"haln"] {
        p.add(tag, ps.manual_joiners(), 0);
    }
    crate::syllabic_common_features(&mut p, false);
    p
}

/// What the pauses need of the plan: which of the non-global features the font has (their masks
/// are none otherwise, as HarfBuzz's are) and the stages of those `would_substitute` asks about.
pub(crate) struct Indic {
    config: Config,
    old_spec: bool,
    zero_context: bool,
    virama: u16,
    masks: [u32; 7],
    stages: [Option<u8>; 5],
}

const M_RPHF: usize = 0;
const M_PREF: usize = 1;
const M_BLWF: usize = 2;
const M_ABVF: usize = 3;
const M_HALF: usize = 4;
const M_PSTF: usize = 5;
const M_INIT: usize = 6;
const S_RPHF: usize = 0;
const S_PREF: usize = 1;
const S_BLWF: usize = 2;
const S_PSTF: usize = 3;
const S_VATU: usize = 4;

impl Indic {
    /// `chosen` is the script GSUB was read with (`dev2` and the like are new-spec);
    /// `has(tag)` whether the font has feature `tag` for it.
    pub fn new(script: Tag, chosen: Option<Tag>, plan: &Plan, has: impl Fn(&[u8; 4]) -> bool, font: &fabric_font::Font) -> Indic {
        let config = config(script);
        let old_spec = config.has_old_spec && chosen.is_none_or(|t| t[3] != b'2');
        let zero_context = !old_spec && &script != b"mlym";
        let mask = |tag: &[u8; 4], m: u32| if has(tag) { m } else { 0 };
        let masks = [mask(b"rphf", RPHF), mask(b"pref", PREF), mask(b"blwf", BLWF), mask(b"abvf", ABVF), mask(b"half", HALF), mask(b"pstf", PSTF), mask(b"init", INIT)];
        let stages = [plan.stage_of(b"rphf"), plan.stage_of(b"pref"), plan.stage_of(b"blwf"), plan.stage_of(b"pstf"), plan.stage_of(b"vatu")];
        let virama = if config.virama == '\0' { 0 } else { font.glyph_index(config.virama) };
        Indic { config, old_spec, zero_context, virama, masks, stages }
    }

    fn would(&self, ctx: &Ctx, stage: usize, glyphs: &[u16]) -> bool {
        ctx.would_substitute(self.stages[stage], glyphs, self.zero_context)
    }
}

/// Each glyph's category and position, and syllables found.
pub(crate) fn setup_syllables(glyphs: &mut [Glyph], work: &Work) {
    let cats: Vec<u8> = glyphs.iter().map(|g| g.category).collect();
    let found = machine().syllables(&cats, work);
    syllabic::number(glyphs, &found);
}

/// Consonants a below-base, post-base or pre-base-reordering form of which the font has, with
/// the virama, before or after it (both orders, as HarfBuzz tries them).
fn consonant_position(ind: &Indic, ctx: &Ctx, consonant: u16) -> u8 {
    let (v, c) = (ind.virama, consonant);
    let both = |stage: usize| ind.would(ctx, stage, &[v, c]) || ind.would(ctx, stage, &[c, v]);
    if both(S_BLWF) || both(S_VATU) {
        pos::BELOW_C
    } else if both(S_PSTF) || both(S_PREF) {
        pos::POST_C
    } else {
        pos::BASE_C
    }
}

pub(crate) fn initial_reordering(ind: &Indic, ctx: &Ctx, glyphs: &mut Vec<Glyph>) {
    if ind.virama != 0 {
        for g in glyphs.iter_mut() {
            if g.position == pos::BASE_C {
                g.position = consonant_position(ind, ctx, g.id);
            }
        }
    }
    syllabic::insert_dotted_circles(glyphs, ctx.font, BROKEN, cat::DOTTEDCIRCLE, Some(cat::REPHA), Some(pos::END));
    for (start, end) in syllabic::syllables(glyphs) {
        match glyphs[start].syllable & 0x0f {
            CONSONANT | VOWEL | STANDALONE | BROKEN => initial_consonant_syllable(ind, ctx, glyphs, start, end),
            _ => {}
        }
    }
}

fn initial_consonant_syllable(ind: &Indic, ctx: &Ctx, info: &mut [Glyph], start: usize, end: usize) {
    let work = ctx.work;
    // Kannada's Ra,H,ZWJ acts as Ra,ZWJ,H
    if &ctx.script == b"knda" && start + 3 <= end && is_one_of(&info[start], flag(cat::RA)) && is_one_of(&info[start + 1], flag(cat::H)) && is_one_of(&info[start + 2], flag(cat::ZWJ)) {
        syllabic::merge_clusters(info, start + 1, start + 3, work);
        info.swap(start + 1, start + 2);
    }

    // 1. The base consonant: from the end, back to a consonant with no below-base or post-base
    // form; a starting Ra,H that forms reph isn't one
    let mut base = end;
    let mut has_reph = false;
    {
        let mut limit = start;
        let mode = ind.config.reph_mode;
        if ind.masks[M_RPHF] != 0 && start + 3 <= end && ((mode == RephMode::Implicit && !is_joiner(&info[start + 2])) || (mode == RephMode::Explicit && info[start + 2].category == cat::ZWJ)) {
            let glyphs = [info[start].id, info[start + 1].id, if mode == RephMode::Explicit { info[start + 2].id } else { 0 }];
            if ind.would(ctx, S_RPHF, &glyphs[..2]) || (mode == RephMode::Explicit && ind.would(ctx, S_RPHF, &glyphs)) {
                limit += 2;
                while limit < end && is_joiner(&info[limit]) {
                    limit += 1;
                }
                base = start;
                has_reph = true;
            }
        } else if mode == RephMode::LogRepha && info[start].category == cat::REPHA {
            limit += 1;
            while limit < end && is_joiner(&info[limit]) {
                limit += 1;
            }
            base = start;
            has_reph = true;
        }

        let mut i = end;
        let mut seen_below = false;
        loop {
            i -= 1;
            if is_consonant(&info[i]) {
                if info[i].position != pos::BELOW_C && (info[i].position != pos::POST_C || seen_below) {
                    base = i;
                    break;
                }
                if info[i].position == pos::BELOW_C {
                    seen_below = true;
                }
                base = i;
            } else if start < i && info[i].category == cat::ZWJ && info[i - 1].category == cat::H {
                // A ZWJ after a halant asks for a half form: the base is no further back
                break;
            }
            if i <= limit {
                break;
            }
        }

        // With no other consonant, Ra is the base, not reph
        if has_reph && base == start && limit - base <= 2 {
            has_reph = false;
        }
    }

    for g in &mut info[start..base] {
        g.position = g.position.min(pos::PRE_C);
    }
    if base < end {
        info[base].position = pos::BASE_C;
    }
    if has_reph {
        info[start].position = pos::RA_TO_BECOME_REPH;
    }

    // Old-spec tags: the first halant after the base goes after the last consonant
    if ind.old_spec {
        let no_double = &ctx.script == b"knda";
        for i in base + 1..end {
            if info[i].category == cat::H {
                let mut j = end - 1;
                while j > i {
                    if is_consonant(&info[j]) || (no_double && info[j].category == cat::H) {
                        break;
                    }
                    j -= 1;
                }
                if info[j].category != cat::H && j > i {
                    info[i..=j].rotate_left(1);
                }
                break;
            }
        }
    }

    // Marks go with what they follow
    {
        let mut last_pos = pos::START;
        for i in start..end {
            let f = flag(info[i].category);
            if f & (JOINERS | flag(cat::N) | flag(cat::RS) | flag(cat::CM) | flag(cat::H)) != 0 {
                info[i].position = last_pos;
                if info[i].category == cat::H && info[i].position == pos::PRE_M {
                    // (Uniscribe doesn't move a halant with a left matra)
                    for j in (start + 1..=i).rev() {
                        if info[j - 1].position != pos::PRE_M {
                            info[i].position = info[j - 1].position;
                            break;
                        }
                    }
                }
            } else if info[i].position != pos::SMVD {
                if info[i].category == cat::MPST && i > start && info[i - 1].category == cat::SM {
                    info[i - 1].position = info[i].position;
                }
                last_pos = info[i].position;
            }
        }
    }
    // Post-base consonants own what's before them since the last consonant or matra
    {
        let mut last = base;
        for i in base + 1..end {
            if is_consonant(&info[i]) {
                for j in last + 1..i {
                    if info[j].position < pos::SMVD {
                        info[j].position = info[i].position;
                    }
                }
                last = i;
            } else if flag(info[i].category) & (flag(cat::M) | flag(cat::MPST)) != 0 {
                last = i;
            }
        }
    }

    {
        // Each glyph's place before sorting, kept in its syllable number for the while
        let syllable = info[start].syllable;
        for (k, g) in info[start..end].iter_mut().enumerate() {
            g.syllable = k.min(254) as u8;
        }
        work.spend(end - start);
        info[start..end].sort_by_key(|g| g.position);

        let (mut first_left_matra, mut last_left_matra) = (end, end);
        base = end;
        for (i, g) in info.iter().enumerate().take(end).skip(start) {
            if g.position == pos::BASE_C {
                base = i;
                break;
            } else if g.position == pos::PRE_M {
                if first_left_matra == end {
                    first_left_matra = i;
                }
                last_left_matra = i;
            }
        }
        // A run of left matras in reverse, each with its nuktas kept after it
        if first_left_matra < last_left_matra {
            info[first_left_matra..=last_left_matra].reverse();
            let mut i = first_left_matra;
            for j in first_left_matra..=last_left_matra {
                if flag(info[j].category) & (flag(cat::M) | flag(cat::MPST)) != 0 {
                    info[i..=j].reverse();
                    i = j + 1;
                }
            }
        }

        // What moved across the base merges clusters with the base, as HarfBuzz merges them
        if ind.old_spec || end - start > 127 {
            syllabic::merge_clusters(info, base, end, work);
        } else {
            for i in base..end {
                if info[i].syllable != 255 {
                    let (mut min, mut max) = (i, i);
                    let mut j = start + info[i].syllable as usize;
                    while j != i {
                        min = min.min(j);
                        max = max.max(j);
                        let next = start + info[j].syllable as usize;
                        info[j].syllable = 255;
                        j = next;
                    }
                    syllabic::merge_clusters(info, base.max(min), max + 1, work);
                }
            }
        }
        for g in &mut info[start..end] {
            g.syllable = syllable;
        }
    }

    // Masks
    for g in info[start..end].iter_mut().take_while(|g| g.position == pos::RA_TO_BECOME_REPH) {
        g.mask |= ind.masks[M_RPHF];
    }
    let mut pre = ind.masks[M_HALF];
    if !ind.old_spec && ind.config.blwf_pre_and_post {
        pre |= ind.masks[M_BLWF];
    }
    for g in &mut info[start..base] {
        g.mask |= pre;
    }
    let post = ind.masks[M_BLWF] | ind.masks[M_ABVF] | ind.masks[M_PSTF];
    for g in &mut info[(base + 1).min(end)..end] {
        g.mask |= post;
    }

    // Old-spec Devanagari: eyelash Ra under half forms takes below-base forms
    if ind.old_spec && &ctx.script == b"deva" {
        for i in start..base.saturating_sub(1) {
            if info[i].category == cat::RA && info[i + 1].category == cat::H && (i + 2 == base || info[i + 2].category != cat::ZWJ) {
                info[i].mask |= ind.masks[M_BLWF];
                info[i + 1].mask |= ind.masks[M_BLWF];
            }
        }
    }

    // A Halant,Ra the font forms a pre-base-reordering form of
    if ind.masks[M_PREF] != 0 && base + 2 < end {
        for i in base + 1..end - 1 {
            if ind.would(ctx, S_PREF, &[info[i].id, info[i + 1].id]) {
                info[i].mask |= ind.masks[M_PREF];
                info[i + 1].mask |= ind.masks[M_PREF];
                break;
            }
        }
    }

    zwnj_turns_half_forms_off(info, start, end, ind.masks[M_HALF]);
}

/// A ZWNJ turns half forms off (`half`, their mask) back to the consonant before it, in the
/// syllable `start..end`. Each goes back no further than the ZWNJ before it, which turned off
/// the rest, so a syllable of any number of joiners is gone through once: going back to the
/// consonant from each, as HarfBuzz does, took the square of a run of joiners in steps, charged
/// to nothing (a consonant, 100,000 ZWNJ and a vowel sign: five thousand million). What it
/// turns off is the same.
fn zwnj_turns_half_forms_off(info: &mut [Glyph], start: usize, end: usize, half: u32) {
    let is_zwnj = |g: &Glyph| is_joiner(g) && g.category == cat::ZWNJ;
    for i in start + 1..end {
        // (A ZWJ turns nothing off)
        if !is_zwnj(&info[i]) {
            continue;
        }
        let mut j = i;
        loop {
            j -= 1;
            crate::layout::done(1);
            info[j].mask &= !half;
            if j <= start || is_consonant(&info[j]) || is_zwnj(&info[j]) {
                break;
            }
        }
    }
}

pub(crate) fn final_reordering(ind: &Indic, ctx: &Ctx, glyphs: &mut [Glyph]) {
    for (start, end) in syllabic::syllables(glyphs) {
        final_syllable(ind, ctx, glyphs, start, end);
    }
}

fn ligated_and_didnt_multiply(g: &Glyph) -> bool {
    g.props & LIGATED != 0 && g.props & MULTIPLIED == 0
}

fn final_syllable(ind: &Indic, ctx: &Ctx, info: &mut [Glyph], start: usize, end: usize) {
    let work = ctx.work;
    let script = ctx.script;
    // A virama a ligature took apart again is a halant again
    if ind.virama != 0 {
        for g in &mut info[start..end] {
            if g.id == ind.virama && g.props & LIGATED != 0 && g.props & MULTIPLIED != 0 {
                g.category = cat::H;
                g.props &= !(LIGATED | MULTIPLIED);
            }
        }
    }

    let mut try_pref = ind.masks[M_PREF] != 0;

    // The base, again
    let mut base = start;
    while base < end {
        if info[base].position >= pos::BASE_C {
            if try_pref && base + 1 < end {
                for i in base + 1..end {
                    if info[i].mask & ind.masks[M_PREF] != 0 {
                        if !(info[i].props & SUBSTITUTED != 0 && ligated_and_didnt_multiply(&info[i])) {
                            // A pre-base-reordering candidate that formed nothing: the base is about here
                            base = i;
                            while base < end && is_halant(&info[base]) {
                                base += 1;
                            }
                            if base < end {
                                info[base].position = pos::BASE_C;
                            }
                            try_pref = false;
                        }
                        break;
                    }
                }
                if base == end {
                    break;
                }
            }
            // Malayalam: past below-base forms that weren't formed
            if &script == b"mlym" {
                let mut i = base + 1;
                while i < end {
                    while i < end && is_joiner(&info[i]) {
                        i += 1;
                    }
                    if i == end || !is_halant(&info[i]) {
                        break;
                    }
                    i += 1;
                    while i < end && is_joiner(&info[i]) {
                        i += 1;
                    }
                    if i < end && is_consonant(&info[i]) && info[i].position == pos::BELOW_C {
                        base = i;
                        info[base].position = pos::BASE_C;
                    }
                    i += 1;
                }
            }
            if start < base && info[base].position > pos::BASE_C {
                base -= 1;
            }
            break;
        }
        base += 1;
    }
    if base == end && start < base && is_one_of(&info[base - 1], flag(cat::ZWJ)) {
        base -= 1;
    }
    if base < end {
        while start < base && is_one_of(&info[base], flag(cat::N) | flag(cat::H)) {
            base -= 1;
        }
    }

    // Pre-base matras move up to after the last halant before the base
    if start + 1 < end && start < base {
        let mut new_pos = if base == end { base - 2 } else { base - 1 };
        if &script != b"mlym" && &script != b"taml" {
            loop {
                while new_pos > start && !is_one_of(&info[new_pos], flag(cat::M) | flag(cat::MPST) | flag(cat::H)) {
                    new_pos -= 1;
                }
                if is_halant(&info[new_pos]) && info[new_pos].position != pos::PRE_M {
                    // A ZWJ after this halant: keep looking further back
                    if new_pos + 1 < end && info[new_pos + 1].category == cat::ZWJ && new_pos > start {
                        new_pos -= 1;
                        continue;
                    }
                } else {
                    new_pos = start;
                }
                break;
            }
        }
        if start < new_pos && info[new_pos].position != pos::PRE_M {
            let mut i = new_pos;
            while i > start {
                if info[i - 1].position == pos::PRE_M {
                    let old_pos = i - 1;
                    if old_pos < base && base <= new_pos {
                        base -= 1;
                    }
                    work.spend(new_pos - old_pos);
                    info[old_pos..=new_pos].rotate_left(1);
                    syllabic::merge_clusters(info, new_pos, end.min(base + 1), work);
                    new_pos -= 1;
                }
                i -= 1;
            }
        } else {
            for i in start..base {
                if info[i].position == pos::PRE_M {
                    syllabic::merge_clusters(info, i, end.min(base + 1), work);
                    break;
                }
            }
        }
    }

    // Reph moves to where the script puts it
    if start + 1 < end && info[start].position == pos::RA_TO_BECOME_REPH && ((info[start].category == cat::REPHA) ^ ligated_and_didnt_multiply(&info[start])) {
        let reph_pos = ind.config.reph_pos;
        let after_halant = |info: &[Glyph]| -> Option<usize> {
            let mut p = start + 1;
            while p < base && !is_halant(&info[p]) {
                p += 1;
            }
            if p < base && is_halant(&info[p]) {
                if p + 1 < base && is_joiner(&info[p + 1]) {
                    p += 1;
                }
                return Some(p);
            }
            None
        };
        let mut found = None;
        if reph_pos != pos::AFTER_POST {
            found = after_halant(info);
            if found.is_none() && reph_pos == pos::AFTER_MAIN {
                let mut p = base;
                while p + 1 < end && info[p + 1].position <= pos::AFTER_MAIN {
                    p += 1;
                }
                if p < end {
                    found = Some(p);
                }
            }
            if found.is_none() && reph_pos == pos::AFTER_SUB {
                let mut p = base;
                while p + 1 < end && !matches!(info[p + 1].position, pos::POST_C | pos::AFTER_POST | pos::SMVD) {
                    p += 1;
                }
                if p < end {
                    found = Some(p);
                }
            }
        }
        if found.is_none() {
            found = after_halant(info);
        }
        let new_reph_pos = found.unwrap_or_else(|| {
            // At the end, before any syllable modifiers; before a final halant after a matra
            let mut p = end - 1;
            while p > start && info[p].position == pos::SMVD {
                p -= 1;
            }
            if is_halant(&info[p]) {
                // (Its bound read each time round, as HarfBuzz's loop reads it)
                let mut i = base + 1;
                while i < p {
                    if flag(info[i].category) & (flag(cat::M) | flag(cat::MPST)) != 0 {
                        p -= 1;
                    }
                    i += 1;
                }
            }
            p
        });
        syllabic::merge_clusters(info, start, new_reph_pos + 1, work);
        work.spend(new_reph_pos - start);
        info[start..=new_reph_pos].rotate_left(1);
        if start < base && base <= new_reph_pos {
            base -= 1;
        }
    }

    // A pre-base-reordering form moves before the base, as a pre-base matra does
    if try_pref && base + 1 < end {
        for i in base + 1..end {
            if info[i].mask & ind.masks[M_PREF] != 0 {
                if ligated_and_didnt_multiply(&info[i]) {
                    let mut new_pos = base;
                    if &script != b"mlym" && &script != b"taml" {
                        while new_pos > start && !is_one_of(&info[new_pos - 1], flag(cat::M) | flag(cat::MPST) | flag(cat::H)) {
                            new_pos -= 1;
                        }
                    }
                    if new_pos > start && is_halant(&info[new_pos - 1]) && new_pos < end && is_joiner(&info[new_pos]) {
                        new_pos += 1;
                    }
                    let old_pos = i;
                    syllabic::merge_clusters(info, new_pos, old_pos + 1, work);
                    work.spend(old_pos - new_pos);
                    info[new_pos..=old_pos].rotate_right(1);
                }
                break;
            }
        }
    }

    // `init` for a left matra starting a word
    if info[start].position == pos::PRE_M && (start == 0 || info[start - 1].word_ends) {
        info[start].mask |= ind.masks[M_INIT];
    }
}

/// HarfBuzz's Indic decompositions: the Unicode ones, but for a few letters it keeps whole.
pub(crate) fn keeps_whole(c: char) -> bool {
    matches!(c, '\u{0931}' | '\u{09DC}' | '\u{09DD}' | '\u{0B94}')
}

/// HarfBuzz's Indic compositions: never onto a mark (split matras stay split), and Bengali
/// Ya,Nukta as Yya though Unicode excludes it.
pub(crate) fn compose(a: char, b: char) -> Option<char> {
    if fabric_unicode::is_mark(a) {
        return None;
    }
    if (a, b) == ('\u{09AF}', '\u{09BC}') {
        return Some('\u{09DF}');
    }
    fabric_unicode::compose(a, b)
}

#[cfg(test)]
mod tests {
    use crate::testing::{one_ligature, shaped, words};

    // Ka, Ra, vowel sign I, virama and the dotted circle (checked against HarfBuzz 15)
    const DEVA: [(u16, u16); 5] = [(0x915, 1), (0x930, 2), (0x93F, 3), (0x94D, 4), (0x25CC, 5)];

    // Ka, Ra, vowel sign I, virama, the dotted circle, vowel sign AA, anusvara, Ssa and ZWJ;
    // `rphf` makes Ra and virama 20
    const DEVA_MORE: [(u16, u16); 9] = [(0x915, 1), (0x930, 2), (0x93F, 3), (0x94D, 4), (0x25CC, 5), (0x93E, 6), (0x902, 7), (0x937, 8), (0x200D, 9)];

    /// Shaped as `script`, in a font whose GSUB's script is `in_font`.
    fn with_reph(in_font: &[u8; 4], script: &[u8; 4], map: &[(u16, u16)], text: &str) -> Vec<(u16, usize)> {
        shaped(in_font, script, map, text, &[(b"rphf", &[0])], &[(4, 0, vec![one_ligature(2, &[4], 20)])])
    }

    // (Checked against HarfBuzz 15)
    #[test]
    fn a_reph_goes_after_the_matras_and_before_the_marks_above() {
        // Devanagari's reph goes after the base's post-base matra, before the anusvara
        assert_eq!(with_reph(b"dev2", b"deva", &DEVA_MORE, "\u{930}\u{94D}\u{915}\u{93E}"), vec![(1, 0), (6, 0), (20, 0)]);
        assert_eq!(with_reph(b"dev2", b"deva", &DEVA_MORE, "\u{930}\u{94D}\u{915}\u{93E}\u{902}"), vec![(1, 0), (6, 0), (20, 0), (7, 4)]);
        // With a conjunct and a left matra: the matra goes before the conjunct
        assert_eq!(with_reph(b"dev2", b"deva", &DEVA_MORE, "\u{930}\u{94D}\u{915}\u{94D}\u{937}\u{93F}"), vec![(1, 0), (4, 0), (20, 0), (3, 4), (8, 4)]);
    }

    // (Checked against HarfBuzz 15)
    #[test]
    fn ra_virama_zwj_is_an_eyelash_ra_not_a_reph_in_old_and_new_devanagari_and_kannada() {
        let eyelash = vec![(2, 0), (4, 1), (1, 3)];
        assert_eq!(with_reph(b"deva", b"deva", &DEVA_MORE, "\u{930}\u{94D}\u{200D}\u{915}"), eyelash);
        assert_eq!(with_reph(b"dev2", b"deva", &DEVA_MORE, "\u{930}\u{94D}\u{200D}\u{915}"), eyelash);
        // Kannada's Ra, virama, ZWJ too; without the ZWJ, a reph (the ZWJ isn't drawn)
        let knda = [(0xC95, 1), (0xCB0, 2), (0xCCD, 4), (0x25CC, 5), (0x200D, 9), (0xCBF, 3)];
        assert_eq!(with_reph(b"knd2", b"knda", &knda, "\u{CB0}\u{CCD}\u{200D}\u{C95}"), eyelash);
        assert_eq!(with_reph(b"knd2", b"knda", &knda, "\u{CB0}\u{CCD}\u{C95}"), vec![(1, 0), (20, 0)]);
    }

    // (Checked against HarfBuzz 15)
    #[test]
    fn a_lone_matra_gets_no_dotted_circle_when_the_font_has_none() {
        let deva = [(0x915, 1), (0x93F, 3)];
        assert_eq!(shaped(b"dev2", b"deva", &deva, "\u{93F}", &[], &[]), vec![(3, 0)]);
        assert_eq!(shaped(b"dev2", b"deva", &deva, "\u{915}\u{93F}\u{93F}", &[], &[]), vec![(3, 0), (3, 0), (1, 0)]);
    }

    // (Checked against HarfBuzz 15)
    #[test]
    fn consonants_matras_and_marks_are_put_in_order_with_their_clusters_merged() {
        // Ka, Ra, I, virama, Ssa, Ta (10), Ya (11), nukta (12), U (13), E (14), anusvara (7)
        let deva = [(0x915, 1), (0x930, 2), (0x93F, 3), (0x94D, 4), (0x25CC, 5), (0x937, 8), (0x924, 10), (0x92F, 11), (0x93C, 12), (0x941, 13), (0x947, 14), (0x902, 7)];
        let plain = |text: &str| shaped(b"dev2", b"deva", &deva, text, &[], &[]);
        assert_eq!(plain("\u{915}\u{94D}\u{924}\u{94D}\u{930}"), vec![(1, 0), (4, 1), (10, 2), (4, 3), (2, 4)]);
        assert_eq!(plain("\u{930}\u{94D}\u{915}\u{94D}\u{937}\u{94D}\u{92F}\u{93F}"), vec![(2, 0), (4, 1), (1, 2), (4, 3), (8, 4), (4, 5), (3, 6), (11, 6)]);
        assert_eq!(plain("\u{915}\u{93C}\u{941}\u{947}\u{902}"), vec![(1, 0), (12, 1), (13, 2), (14, 3), (7, 4)]);
        assert_eq!(plain("\u{915}\u{947}\u{941}\u{93C}"), vec![(1, 0), (14, 1), (13, 2), (12, 3)]);
        // Ka and virama made a half form (21): the I goes before it, merging their clusters
        let half = shaped(b"dev2", b"deva", &deva, "\u{915}\u{94D}\u{937}\u{93F}\u{941}", &[(b"half", &[0])], &[(4, 0, vec![one_ligature(1, &[4], 21)])]);
        assert_eq!(half, vec![(3, 0), (21, 0), (8, 0), (13, 4)]);
    }

    // (Checked against HarfBuzz 15)
    #[test]
    fn a_dotted_circle_put_between_two_vowels_has_the_second_vowels_properties() {
        // A (1) then candra E (2), which together look like another vowel: a dotted circle (3)
        // goes between them. In a font without GDEF it's a mark, as the vowel sign is, so a
        // lookup passing over bases (making it 9) still reaches it
        let deva = [(0x905, 1), (0x945, 2), (0x25CC, 3)];
        let circle_to_9 = words(&[1, 6, 6, 1, 1, 3]);
        assert_eq!(shaped(b"dev2", b"deva", &deva, "\u{905}\u{945}", &[(b"ccmp", &[0])], &[(1, 0x02, vec![circle_to_9])]), vec![(1, 0), (9, 1), (2, 1)]);
    }

    /// A consonant then thousands of ZWNJ: each went back to the consonant, the square of them
    /// in steps, which no work was charged for. What's turned off is as HarfBuzz turns it off:
    /// from each ZWNJ back to the consonant before it, and that consonant.
    #[test]
    fn a_run_of_joiners_is_gone_through_once_turning_half_forms_off() {
        use super::{HALF, cat, zwnj_turns_half_forms_off};
        use crate::layout::done_so_far;
        use crate::testing::glyph;
        let of = |cats: &[u8]| -> Vec<crate::Glyph> {
            cats.iter()
                .map(|&c| {
                    let mut g = glyph(1, 0);
                    (g.category, g.mask) = (c, HALF | 1);
                    g
                })
                .collect()
        };
        // As HarfBuzz's loop has it
        let reference = |info: &mut [crate::Glyph]| {
            for i in 1..info.len() {
                if super::is_joiner(&info[i]) {
                    let non_joiner = info[i].category == cat::ZWNJ;
                    let mut j = i;
                    loop {
                        j -= 1;
                        if non_joiner {
                            info[j].mask &= !HALF;
                        }
                        if j == 0 || super::is_consonant(&info[j]) {
                            break;
                        }
                    }
                }
            }
        };
        let n = 4000;
        let mut cats = vec![cat::ZWNJ; n];
        cats[0] = cat::C;
        let mut info = of(&cats);
        let before = done_so_far();
        zwnj_turns_half_forms_off(&mut info, 0, n, HALF);
        let taken = done_so_far() - before;
        assert!(taken <= 2 * n, "{taken} steps for {n} glyphs");
        assert!(info[..n - 1].iter().all(|g| g.mask == 1) && info[n - 1].mask == HALF | 1);
        // Joiners of both kinds, consonants, matras and a ZWNJ that ligated (no longer a joiner),
        // in every order of six
        let kinds = [cat::C, cat::ZWNJ, cat::ZWJ, cat::M];
        for code in 0..kinds.len().pow(6) {
            let cats: Vec<u8> = (0..6).map(|k| kinds[code / kinds.len().pow(k) % kinds.len()]).collect();
            for ligated in [None, Some(2), Some(4)] {
                let (mut ours, mut theirs) = (of(&cats), of(&cats));
                if let Some(k) = ligated {
                    ours[k].props |= crate::LIGATED;
                    theirs[k].props |= crate::LIGATED;
                }
                zwnj_turns_half_forms_off(&mut ours, 0, 6, HALF);
                reference(&mut theirs);
                let masks = |v: &[crate::Glyph]| v.iter().map(|g| g.mask).collect::<Vec<_>>();
                assert_eq!(masks(&ours), masks(&theirs), "{cats:?}, {ligated:?} ligated");
            }
        }
    }

    #[test]
    fn a_vowel_sign_written_after_its_consonant_is_drawn_before_it() {
        assert_eq!(shaped(b"dev2", b"deva", &DEVA, "\u{915}\u{93F}", &[], &[]), vec![(3, 0), (1, 0)]);
    }

    #[test]
    fn a_vowel_sign_with_no_consonant_goes_on_a_dotted_circle() {
        assert_eq!(shaped(b"dev2", b"deva", &DEVA, "\u{93F}", &[], &[]), vec![(3, 0), (5, 0)]);
    }

    #[test]
    fn ra_and_virama_before_a_consonant_become_a_reph_drawn_after_it() {
        // `rphf` makes Ra and the virama glyph 20
        let rphf = [(4, 0, vec![words(&[1, 8, 1, 14, 1, 1, 2, 1, 4, 20, 2, 4])])];
        assert_eq!(shaped(b"dev2", b"deva", &DEVA, "\u{930}\u{94D}\u{915}", &[(b"rphf", &[0])], &rphf), vec![(1, 0), (20, 0)]);
        assert_eq!(shaped(b"dev2", b"deva", &DEVA, "\u{930}\u{94D}\u{915}\u{93F}", &[(b"rphf", &[0])], &rphf), vec![(3, 0), (1, 0), (20, 0)]);
    }
}
