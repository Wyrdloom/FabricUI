//! # Fabric Bidi
//!
//! The Unicode Bidirectional Algorithm (UAX #9) for Fabric UI's text: each character's
//! embedding level in a paragraph (explicit embeddings, overrides and isolates, weak and neutral
//! types, bracket pairs), then the visual order of a line's characters.
//!
//! Levels are even for left-to-right and odd for right-to-left.

use fabric_unicode::{BidiClass, BidiClass::*, bidi_class, bracket};

const MAX_DEPTH: u8 = 125;

/// A paragraph's levels: one per character.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Paragraph {
    /// The paragraph's own level: 0 (left to right) or 1 (right to left).
    pub level: u8,
    pub levels: Vec<u8>,
}

impl Paragraph {
    /// Whether any character is right to left.
    pub fn has_rtl(&self) -> bool {
        self.levels.iter().any(|l| l % 2 == 1)
    }
}

/// The level of the first strong character (outside isolates), or None.
fn first_strong(classes: &[BidiClass]) -> Option<u8> {
    let mut isolates = 0;
    for &c in classes {
        match c {
            LRI | RLI | FSI => isolates += 1,
            PDI if isolates > 0 => isolates -= 1,
            L if isolates == 0 => return Some(0),
            R | AL if isolates == 0 => return Some(1),
            B => break,
            _ => {}
        }
    }
    None
}

/// Resolves the levels of `text`, one paragraph (it shouldn't hold paragraph separators).
/// `base` forces the paragraph's level, 0 for left to right or 1 for right to left (only its
/// last bit counts); None takes it from its first strong character.
pub fn paragraph(text: &[char], base: Option<u8>) -> Paragraph {
    let original: Vec<BidiClass> = text.iter().map(|&c| bidi_class(c)).collect();
    let level = base.map(|b| b & 1).unwrap_or_else(|| first_strong(&original).unwrap_or(0));
    let n = text.len();
    let mut classes = original.clone();
    let mut levels = vec![level; n];

    // X1-X8: explicit embeddings, overrides and isolates
    #[derive(Clone, Copy)]
    struct Entry {
        level: u8,
        override_: Option<BidiClass>,
        isolate: bool,
    }
    let mut stack = vec![Entry { level, override_: None, isolate: false }];
    let (mut overflow_isolates, mut overflow_embeddings, mut valid_isolates) = (0usize, 0usize, 0usize);
    // BD9 in one pass: each isolate initiator's matching PDI, whether a PDI is matched, and each
    // FSI's direction (the first strong character inside it, outside isolates nested in it)
    let mut matching_pdi: Vec<Option<usize>> = vec![None; n];
    let mut matched = vec![false; n];
    let mut fsi_rtl = vec![false; n];
    {
        let mut open: Vec<(usize, Option<u8>)> = Vec::new();
        for (i, &c) in original.iter().enumerate() {
            match c {
                LRI | RLI | FSI => open.push((i, None)),
                PDI => {
                    if let Some((start, strong)) = open.pop() {
                        matching_pdi[start] = Some(i);
                        matched[i] = true;
                        fsi_rtl[start] = strong == Some(1);
                    }
                }
                L | R | AL => {
                    if let Some(top) = open.last_mut()
                        && top.1.is_none()
                    {
                        top.1 = Some(if c == L { 0 } else { 1 });
                    }
                }
                _ => {}
            }
        }
        for (start, strong) in open {
            fsi_rtl[start] = strong == Some(1);
        }
    }
    for i in 0..n {
        let c = original[i];
        let top = *stack.last().unwrap();
        match c {
            RLE | LRE | RLO | LRO => {
                let rtl = matches!(c, RLE | RLO);
                let next = if rtl { (top.level + 1) | 1 } else { (top.level + 2) & !1 };
                levels[i] = top.level;
                if next <= MAX_DEPTH && overflow_isolates == 0 && overflow_embeddings == 0 {
                    let override_ = match c {
                        RLO => Some(R),
                        LRO => Some(L),
                        _ => None,
                    };
                    stack.push(Entry { level: next, override_, isolate: false });
                } else if overflow_isolates == 0 {
                    overflow_embeddings += 1;
                }
            }
            RLI | LRI | FSI => {
                levels[i] = top.level;
                if let Some(o) = top.override_ {
                    classes[i] = o;
                }
                let rtl = match c {
                    RLI => true,
                    LRI => false,
                    _ => fsi_rtl[i],
                };
                let next = if rtl { (top.level + 1) | 1 } else { (top.level + 2) & !1 };
                if next <= MAX_DEPTH && overflow_isolates == 0 && overflow_embeddings == 0 {
                    valid_isolates += 1;
                    stack.push(Entry { level: next, override_: None, isolate: true });
                } else {
                    overflow_isolates += 1;
                }
            }
            PDI => {
                if overflow_isolates > 0 {
                    overflow_isolates -= 1;
                } else if valid_isolates > 0 {
                    overflow_embeddings = 0;
                    while !stack.last().unwrap().isolate {
                        stack.pop();
                    }
                    stack.pop();
                    valid_isolates -= 1;
                }
                let top = *stack.last().unwrap();
                levels[i] = top.level;
                if let Some(o) = top.override_ {
                    classes[i] = o;
                }
            }
            PDF => {
                levels[i] = top.level;
                if overflow_isolates > 0 {
                } else if overflow_embeddings > 0 {
                    overflow_embeddings -= 1;
                } else if !top.isolate && stack.len() >= 2 {
                    stack.pop();
                }
            }
            B => levels[i] = level,
            BN => levels[i] = top.level,
            _ => {
                levels[i] = top.level;
                if let Some(o) = top.override_ {
                    classes[i] = o;
                }
            }
        }
    }

    // X9: embedding controls and boundary neutrals are left out of what follows
    let removed = |c: BidiClass| matches!(c, RLE | LRE | RLO | LRO | PDF | BN);
    let kept: Vec<usize> = (0..n).filter(|&i| !removed(original[i])).collect();

    // X10: level runs, joined into isolating run sequences across isolates
    let mut runs: Vec<Vec<usize>> = Vec::new();
    for &i in &kept {
        match runs.last_mut() {
            Some(run) if levels[*run.last().unwrap()] == levels[i] => run.push(i),
            _ => runs.push(vec![i]),
        }
    }
    // Each run by the character it starts at
    let mut run_at = vec![usize::MAX; n];
    for (r, run) in runs.iter().enumerate() {
        run_at[run[0]] = r;
    }
    let mut sequences: Vec<Vec<usize>> = Vec::new();
    let mut used = vec![false; runs.len()];
    for r in 0..runs.len() {
        if used[r] {
            continue;
        }
        // A run starting with a PDI that matches an initiator belongs to that initiator's sequence
        let first = runs[r][0];
        if original[first] == PDI && matched[first] {
            continue;
        }
        let mut seq = Vec::new();
        let mut cur = r;
        loop {
            used[cur] = true;
            seq.extend(runs[cur].iter().copied());
            let last = *runs[cur].last().unwrap();
            match (matches!(original[last], LRI | RLI | FSI), matching_pdi[last]) {
                (true, Some(pdi)) if run_at[pdi] != usize::MAX => cur = run_at[pdi],
                _ => break,
            }
        }
        sequences.push(seq);
    }

    for seq in &sequences {
        resolve_sequence(seq, text, &original, &mut classes, &levels, level, n, &matching_pdi);
    }

    // I1, I2: implicit levels
    let mut resolved = levels.clone();
    for &i in &kept {
        let l = levels[i];
        resolved[i] = match (l % 2, classes[i]) {
            (0, R) => l + 1,
            (0, AN | EN) => l + 2,
            (1, L | EN | AN) => l + 1,
            _ => l,
        };
    }
    // Removed characters take the level of the character before them
    for i in 0..n {
        if removed(original[i]) {
            resolved[i] = if i > 0 { resolved[i - 1] } else { level };
        }
    }
    // L1: separators, and whitespace and isolates before them or the end, go back to the
    // paragraph's level
    let mut trailing = true;
    for i in (0..n).rev() {
        match original[i] {
            S | B => {
                resolved[i] = level;
                trailing = true;
            }
            WS | FSI | LRI | RLI | PDI | BN | RLE | LRE | RLO | LRO | PDF if trailing => resolved[i] = level,
            _ => trailing = false,
        }
    }
    Paragraph { level, levels: resolved }
}

#[allow(clippy::too_many_arguments)]
fn resolve_sequence(seq: &[usize], text: &[char], original: &[BidiClass], classes: &mut [BidiClass], levels: &[u8], para: u8, n: usize, matching_pdi: &[Option<usize>]) {
    let level = levels[seq[0]];
    // sos and eos: the higher of this level and the neighbouring one, as a strong type
    let before = (0..seq[0]).rev().find(|&i| !matches!(original[i], RLE | LRE | RLO | LRO | PDF | BN)).map_or(para, |i| levels[i]);
    let last = *seq.last().unwrap();
    let ends_in_isolate = matches!(original[last], LRI | RLI | FSI) && matching_pdi[last].is_none();
    let after = if ends_in_isolate { para } else { (last + 1..n).find(|&i| !matches!(original[i], RLE | LRE | RLO | LRO | PDF | BN)).map_or(para, |i| levels[i]) };
    let strong = |l: u8| if l % 2 == 1 { R } else { L };
    let sos = strong(level.max(before));
    let eos = strong(level.max(after));
    let get = |classes: &[BidiClass], k: usize| classes[seq[k]];
    let m = seq.len();

    // W1: NSM takes the type of the character before (ON after an isolate)
    for k in 0..m {
        if get(classes, k) == NSM {
            classes[seq[k]] = if k == 0 {
                sos
            } else {
                match get(classes, k - 1) {
                    LRI | RLI | FSI | PDI => ON,
                    c => c,
                }
            };
        }
    }
    // W2: EN after AL is AN; W3: AL is R
    let mut last_strong = sos;
    for k in 0..m {
        match get(classes, k) {
            c @ (L | R | AL) => last_strong = c,
            EN if last_strong == AL => classes[seq[k]] = AN,
            _ => {}
        }
    }
    for k in 0..m {
        if get(classes, k) == AL {
            classes[seq[k]] = R;
        }
    }
    // W4: a single ES between ENs is EN; a single CS between two of the same number is that
    for k in 1..m.saturating_sub(1) {
        let (a, c, b) = (get(classes, k - 1), get(classes, k), get(classes, k + 1));
        if c == ES && a == EN && b == EN {
            classes[seq[k]] = EN;
        } else if c == CS && a == b && matches!(a, EN | AN) {
            classes[seq[k]] = a;
        }
    }
    // W5: ETs next to an EN are EN
    let mut k = 0;
    while k < m {
        if get(classes, k) == ET {
            let start = k;
            while k < m && get(classes, k) == ET {
                k += 1;
            }
            let touches = (start > 0 && get(classes, start - 1) == EN) || (k < m && get(classes, k) == EN);
            if touches {
                for j in start..k {
                    classes[seq[j]] = EN;
                }
            }
        } else {
            k += 1;
        }
    }
    // W6: other separators and terminators are ON
    for k in 0..m {
        if matches!(get(classes, k), ES | ET | CS) {
            classes[seq[k]] = ON;
        }
    }
    // W7: EN after L (or at the start, after sos L) is L
    let mut last_strong = sos;
    for k in 0..m {
        match get(classes, k) {
            c @ (L | R) => last_strong = c,
            EN if last_strong == L => classes[seq[k]] = L,
            _ => {}
        }
    }

    // N0: bracket pairs take the direction of what's inside them, or around them
    let embedding = strong(level);
    let mut pairs: Vec<(usize, usize)> = Vec::new();
    let mut opened: Vec<(char, usize)> = Vec::new();
    for k in 0..m {
        if get(classes, k) != ON {
            continue;
        }
        let c = text[seq[k]];
        match bracket(c) {
            Some((close, true)) => {
                if opened.len() >= 63 {
                    break;
                }
                opened.push((close, k));
            }
            Some((_, false)) => {
                // Canonically equivalent angle brackets count as the same
                let canon = |c: char| match c {
                    '\u{232A}' => '\u{3009}',
                    c => c,
                };
                if let Some(at) = opened.iter().rposition(|&(close, _)| canon(close) == canon(c)) {
                    pairs.push((opened[at].1, k));
                    opened.truncate(at);
                }
            }
            None => {}
        }
    }
    pairs.sort();
    let direction = |c: BidiClass| match c {
        L => Some(L),
        R | AN | EN => Some(R),
        _ => None,
    };
    // The strong direction before each pair's opening bracket, found by one scan along the
    // sequence (brackets resolved before count, as N0 says)
    let (mut scanned, mut before) = (0usize, sos);
    for &(open, close) in &pairs {
        while scanned < open {
            if let Some(d) = direction(get(classes, scanned)) {
                before = d;
            }
            scanned += 1;
        }
        let inside: Vec<BidiClass> = (open + 1..close).filter_map(|k| direction(get(classes, k))).collect();
        let resolved = if inside.contains(&embedding) {
            Some(embedding)
        } else if let Some(&other) = inside.first() {
            // Only the opposite direction inside: it wins if the context before agrees
            Some(if before == other { other } else { embedding })
        } else {
            None
        };
        if let Some(d) = resolved {
            for k in [open, close] {
                classes[seq[k]] = d;
            }
            // NSMs after a bracket take its new type
            for k in [open, close] {
                let mut j = k + 1;
                while j < m && original[seq[j]] == NSM {
                    classes[seq[j]] = d;
                    j += 1;
                }
            }
        }
    }

    // N1, N2: neutrals between two of the same direction take it, others the embedding's
    let is_neutral = |c: BidiClass| matches!(c, B | S | WS | ON | LRI | RLI | FSI | PDI);
    let mut k = 0;
    while k < m {
        if !is_neutral(get(classes, k)) {
            k += 1;
            continue;
        }
        let start = k;
        while k < m && is_neutral(get(classes, k)) {
            k += 1;
        }
        let before = if start == 0 { sos } else { direction(get(classes, start - 1)).unwrap_or(embedding) };
        let after = if k == m { eos } else { direction(get(classes, k)).unwrap_or(embedding) };
        let d = if before == after { before } else { embedding };
        for j in start..k {
            classes[seq[j]] = d;
        }
    }
}

/// The levels of a line of a paragraph (`range` of its characters), with rule L1 applied at the
/// line's end: whitespace and isolate controls before the end of the line go back to the
/// paragraph's level, as they do before separators, so a line that wraps after a space between
/// right-to-left words keeps that space at the paragraph's end of the line.
pub fn line_levels(text: &[char], paragraph: &Paragraph, range: std::ops::Range<usize>) -> Vec<u8> {
    let mut levels = paragraph.levels[range.clone()].to_vec();
    for (k, &c) in text[range].iter().enumerate().rev() {
        match bidi_class(c) {
            WS | FSI | LRI | RLI | PDI | BN | RLE | LRE | RLO | LRO | PDF => levels[k] = paragraph.level,
            _ => break,
        }
    }
    levels
}

/// The visual order of characters `range` of a paragraph's line (rule L2): their indices, left
/// to right.
pub fn visual_order(levels: &[u8], range: std::ops::Range<usize>) -> Vec<usize> {
    let mut order: Vec<usize> = range.clone().collect();
    let line = &levels[range.clone()];
    let Some(&highest) = line.iter().max() else { return order };
    let lowest_odd = line.iter().copied().filter(|l| l % 2 == 1).min().unwrap_or(highest.saturating_add(1));
    let mut level = highest;
    while level >= lowest_odd && level > 0 {
        let mut k = 0;
        while k < order.len() {
            if levels[order[k]] >= level {
                let start = k;
                while k < order.len() && levels[order[k]] >= level {
                    k += 1;
                }
                order[start..k].reverse();
            } else {
                k += 1;
            }
        }
        level -= 1;
    }
    order
}

#[cfg(test)]
mod tests {
    use super::*;

    fn levels(s: &str) -> Vec<u8> {
        paragraph(&s.chars().collect::<Vec<_>>(), None).levels
    }
    fn visual(s: &str) -> String {
        let chars: Vec<char> = s.chars().collect();
        let p = paragraph(&chars, None);
        visual_order(&p.levels, 0..chars.len()).into_iter().map(|i| chars[i]).collect()
    }

    #[test]
    fn left_to_right_text_stays_as_it_is() {
        assert_eq!(levels("abc def"), vec![0; 7]);
        assert_eq!(visual("abc def"), "abc def");
    }

    #[test]
    fn right_to_left_text_reverses() {
        assert_eq!(paragraph(&"אבג".chars().collect::<Vec<_>>(), None).level, 1);
        assert_eq!(visual("אבג דה"), "הד גבא");
    }

    #[test]
    fn hebrew_in_english_and_english_in_hebrew() {
        assert_eq!(visual("ab אבג cd"), "ab גבא cd");
        // A Hebrew paragraph: the English word keeps its own order, at the right place
        assert_eq!(visual("אב cd גד"), "דג cd בא");
    }

    #[test]
    fn numbers_keep_their_order_in_right_to_left_text() {
        assert_eq!(visual("אב 123 גד"), "דג 123 בא");
        // Arabic: digits after a letter become Arabic numbers, still left to right
        assert_eq!(visual("س 12"), "12 س");
    }

    #[test]
    fn brackets_follow_what_they_hold() {
        // In a right-to-left paragraph, (ab) keeps its brackets around the English
        let v = visual("א (ab) ב");
        assert!(v.contains("(ab)") || v.contains(")ab("), "{v}");
        let p = paragraph(&"א (ab) ב".chars().collect::<Vec<_>>(), None);
        assert_eq!(p.levels[2], p.levels[5], "both brackets alike");
    }

    #[test]
    fn isolates_and_overrides() {
        // An RLI ... PDI holds Hebrew in an English paragraph without touching what's around it
        let s = "a \u{2067}אב\u{2069} b";
        let p = paragraph(&s.chars().collect::<Vec<_>>(), None);
        assert_eq!(p.level, 0);
        assert_eq!((p.levels[3], p.levels[4]), (1, 1));
        // RLO forces English letters right to left
        assert_eq!(visual("\u{202E}abc\u{202C}"), "\u{202E}cba\u{202C}", "the controls themselves stay put");
    }

    #[test]
    fn trailing_spaces_take_the_paragraphs_level() {
        let p = paragraph(&"ab אב  ".chars().collect::<Vec<_>>(), None);
        assert_eq!(&p.levels[5..], &[0, 0]);
    }
}

#[cfg(test)]
mod line_tests {
    use super::*;

    #[test]
    fn a_space_ending_a_line_takes_the_paragraphs_level() {
        // An English paragraph: two Hebrew words, wrapped after the space between them
        let text: Vec<char> = "ab אב גד".chars().collect();
        let p = paragraph(&text, None);
        assert_eq!(p.levels[5], 1, "inside the line, the space between Hebrew words is right to left");
        let first_line = line_levels(&text, &p, 0..6);
        assert_eq!(first_line[5], 0, "at the end of a line it goes back to the paragraph's level");
        assert_eq!(&first_line[3..5], &[1, 1], "the Hebrew stays right to left");
        // Visually, the space stays at the line's end, on the right
        let order = visual_order(&first_line, 0..6);
        assert_eq!(order.last(), Some(&5));
    }

    #[test]
    fn a_forced_level_is_left_to_right_or_right_to_left() {
        let text: Vec<char> = "\u{0633}1 a".chars().collect();
        for (base, level) in [(254, 0), (255, 1), (2, 0), (1, 1)] {
            let p = paragraph(&text, Some(base));
            assert_eq!((p.level, p.levels.clone()), (level, paragraph(&text, Some(level)).levels), "base {base}");
        }
        // Levels as high as a u8 goes are put in order without overflowing
        assert_eq!((visual_order(&[255, 255, 254], 0..3), visual_order(&[254, 254], 0..2)), (vec![1, 0, 2], vec![0, 1]));
    }

    #[test]
    fn long_runs_of_isolates_are_quick() {
        // Thousands of nested and sequential isolates: each is matched in one pass
        let mut text = String::new();
        for _ in 0..3000 {
            text.push_str("\u{2068}a\u{2069}");
        }
        for _ in 0..60 {
            text.push('\u{2068}');
        }
        text.push('א');
        let chars: Vec<char> = text.chars().collect();
        let p = paragraph(&chars, None);
        assert_eq!(p.levels.len(), chars.len());
        assert_eq!(p.level, 0, "the first strong character outside isolates decides, and there's none");
    }
}

#[cfg(test)]
mod conformance {
    /// Every case in Unicode's BidiCharacterTest.txt: the paragraph level, each character's level
    /// (where it has one: removed controls don't), and the visual order.
    #[test]
    fn unicodes_bidi_character_tests_all_pass() {
        let data = fabric_png::inflate_zlib(include_bytes!("../tests/BidiCharacterTest.zlib"), 16 << 20).unwrap();
        let text = String::from_utf8(data).unwrap();
        let mut failed = Vec::new();
        let mut cases = 0;
        for line in text.lines() {
            let f: Vec<&str> = line.split(';').collect();
            let chars: Vec<char> = f[0].split_whitespace().map(|h| char::from_u32(u32::from_str_radix(h, 16).unwrap()).unwrap()).collect();
            let base = match f[1] {
                "0" => Some(0),
                "1" => Some(1),
                _ => None,
            };
            let level: u8 = f[2].parse().unwrap();
            let levels: Vec<Option<u8>> = f[3].split_whitespace().map(|v| v.parse().ok()).collect();
            let order: Vec<usize> = f[4].split_whitespace().map(|v| v.parse().unwrap()).collect();
            let p = super::paragraph(&chars, base);
            let visual: Vec<usize> = super::visual_order(&p.levels, 0..chars.len()).into_iter().filter(|&i| levels[i].is_some()).collect();
            let ok = p.level == level && levels.iter().zip(&p.levels).all(|(e, l)| e.is_none_or(|e| e == *l)) && visual == order;
            if !ok && failed.len() < 5 {
                failed.push(line.to_string());
            }
            cases += 1;
        }
        assert!(cases > 90_000, "{cases} cases");
        assert!(failed.is_empty(), "{failed:#?}");
    }
}
