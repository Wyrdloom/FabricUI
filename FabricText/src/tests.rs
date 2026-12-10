use super::*;

#[cfg(any(feature = "arabic", feature = "bidi"))]
const ARABIC: &[u8] = include_bytes!("../tests/fonts/NotoSansArabic-test.ttf");
#[cfg(feature = "color")]
const EMOJI: &[u8] = include_bytes!("../tests/fonts/NotoColorEmoji-test.ttf");
const CJK: &[u8] = include_bytes!("../tests/fonts/NotoSansCJK-test.otf");

/// Fonts that never read the system's, so tests see the same fonts on every machine.
fn own_fonts() -> Fonts {
    let mut f = Fonts::new();
    f.set_system_fonts(false);
    f
}

#[test]
fn lays_out_and_wraps() {
    let mut f = own_fonts();
    let one = f.layout("hello world", FontId::DEFAULT, 14.0, None);
    assert_eq!(one.rows.len(), 1);
    assert!(one.size.x > 40.0 && one.size.x < 120.0, "{}", one.size.x);
    let wrapped = f.layout("hello world", FontId::DEFAULT, 14.0, Some(one.size.x * 0.7));
    assert_eq!(wrapped.rows.len(), 2);
    assert_eq!(wrapped.rows[1].char_start, 6, "breaks after the space");
    let lines = f.layout("a\nbc", FontId::DEFAULT, 14.0, None);
    assert_eq!(lines.rows.len(), 2);
    assert_eq!(lines.rows[1].char_start, 2);
    // A word longer than the width breaks where it must
    let long = f.layout("abcdefghij", FontId::DEFAULT, 14.0, Some(30.0));
    assert!(long.rows.len() >= 3 && long.rows.iter().all(|r| r.x.len() > 1));
}

#[test]
fn carets_follow_characters() {
    let mut f = own_fonts();
    let g = f.layout("abc", FontId::DEFAULT, 14.0, None);
    let x: Vec<f32> = (0..=3).map(|i| g.caret_pos(i).x).collect();
    assert!(x.windows(2).all(|w| w[1] > w[0]));
    assert_eq!(g.char_at(vec2(x[2] + 0.4, 5.0)), 2);
    assert_eq!(g.char_at(vec2(1000.0, 5.0)), 3);
    assert_eq!(g.glyphs.len(), 3);
}

#[test]
fn glyphs_are_rasterized_once() {
    let mut f = own_fonts();
    let a = f.layout("aaaa", FontId::DEFAULT, 20.0, None);
    assert_eq!(a.glyphs.len(), 4);
    // An "a" at up to four sub-pixel offsets, each rasterized once
    let made = f.glyphs.values().filter(|g| g.width > 0).count();
    assert!((1..=4).contains(&made), "{made}");
    f.layout("aaaa aaaa aaaa", FontId::DEFAULT, 20.0, None);
    assert!(f.glyphs.values().filter(|g| g.width > 0).count() <= 4);
}

#[test]
fn ideographs_wrap_between_any_two() {
    let mut f = own_fonts();
    f.add_font(CJK).unwrap();
    let one = f.layout("漢字かな", FontId::DEFAULT, 16.0, None);
    assert_eq!(one.glyphs.len(), 4, "drawn from the CJK font");
    let wrapped = f.layout("漢字かな", FontId::DEFAULT, 16.0, Some(one.size.x * 0.6));
    assert_eq!(wrapped.rows.len(), 2);
    assert_eq!(wrapped.rows[1].char_start, 2);
}

#[test]
fn a_character_the_font_lacks_comes_from_another_loaded_font() {
    let mut f = own_fonts();
    let before = f.layout("a漢", FontId::DEFAULT, 16.0, None);
    // (However many the features load with Noto Sans: the bundled monospaced faces with `mono`)
    let faces = f.face_count();
    f.add_font(CJK).unwrap();
    let after = f.layout("a漢", FontId::DEFAULT, 16.0, None);
    // Before, Noto Sans's box for what it lacks; after, the ideograph, much wider
    assert!(after.glyphs[1].rect.width() > before.glyphs.get(1).map_or(0.0, |g| g.rect.width()));
    assert_eq!(f.face_count(), faces + 1, "the added font's face");
}

#[cfg(feature = "arabic")]
#[test]
fn arabic_letters_join_into_one_word() {
    let mut f = own_fonts();
    f.add_font(ARABIC).unwrap();
    let word = f.layout("سلام", FontId::DEFAULT, 16.0, None).size.x;
    let apart: f32 = "سلام".chars().map(|c| f.layout(&c.to_string(), FontId::DEFAULT, 16.0, None).size.x).sum();
    assert!(word < apart, "joined {word}, apart {apart}");
}

#[cfg(feature = "bidi")]
#[test]
fn right_to_left_text_runs_right_to_left_beside_left_to_right() {
    let mut f = own_fonts();
    f.add_font(ARABIC).unwrap();
    let rtl = f.layout("سلام", FontId::DEFAULT, 16.0, None);
    let x = &rtl.rows[0].x;
    assert_eq!(x.len(), 5);
    assert!(x.windows(2).all(|w| w[1] <= w[0]) && x[0] > x[4], "carets move left: {x:?}");
    let mixed = f.layout("ab سلام", FontId::DEFAULT, 16.0, None);
    let x = &mixed.rows[0].x;
    assert!(x[0] < x[1] && x[1] < x[2], "the Latin runs right: {x:?}");
    assert!(x[3] > x[6], "the Arabic runs left after it: {x:?}");
    // A click finds the character drawn there
    assert_eq!(mixed.char_at(vec2(x[4], 5.0)), 4);
}

#[cfg(feature = "color")]
#[test]
fn an_emoji_is_drawn_in_its_own_colours() {
    let mut f = own_fonts();
    f.add_font(EMOJI).unwrap();
    let g = f.layout("a😀", FontId::DEFAULT, 16.0, None);
    assert_eq!(g.rows[0].x.len(), 3, "the emoji is one character");
    assert_eq!(g.glyphs.iter().map(|g| g.color).collect::<Vec<_>>(), vec![false, true]);
    assert!(g.glyphs[1].rect.width() > 8.0);
    // With its variation selector, still one emoji and one caret stop
    let selected = f.layout("😀\u{FE0F}", FontId::DEFAULT, 16.0, None);
    assert_eq!(selected.glyphs.len(), 1);
}

#[cfg(feature = "system-fonts")]
#[test]
fn the_systems_fonts_are_read_only_when_a_character_needs_them() {
    let mut f = Fonts::new();
    f.layout("Hello, world", FontId::DEFAULT, 14.0, None);
    assert!(f.system.is_none());
    f.layout("漢字", FontId::DEFAULT, 14.0, None);
    assert!(f.system.is_some());
    let mut off = own_fonts();
    off.layout("漢字", FontId::DEFAULT, 14.0, None);
    assert!(off.system.is_none());
}

#[test]
fn text_is_laid_out_once_and_again_after_the_scale_changes() {
    let mut f = own_fonts();
    let first = f.layout("cached", FontId::DEFAULT, 14.0, None);
    assert_eq!(f.layouts.recent.len(), 1);
    let again = f.layout("cached", FontId::DEFAULT, 14.0, None);
    assert_eq!((f.layouts.recent.len(), first.size), (1, again.size));
    f.set_pixels_per_point(2.0);
    assert!(f.layouts.recent.is_empty());
}

#[test]
fn a_selection_is_highlighted_where_its_characters_are_drawn() {
    let mut f = own_fonts();
    let g = f.layout("abc def", FontId::DEFAULT, 14.0, None);
    let rects = g.selection_rects(1, 5);
    assert_eq!(rects.len(), 1);
    assert_eq!((rects[0].min.x, rects[0].max.x), (g.rows[0].x[1], g.rows[0].x[5]));
    assert!(g.selection_rects(3, 3).is_empty());
    // Across a line break, a rectangle on each row
    let two = f.layout("abc\ndef", FontId::DEFAULT, 14.0, None);
    let rects = two.selection_rects(1, 6);
    assert_eq!(rects.len(), 2);
    assert!(rects[1].min.y > rects[0].min.y);
}

#[cfg(feature = "bidi")]
#[test]
fn a_right_to_left_selection_is_highlighted_the_right_way_round() {
    let mut f = own_fonts();
    f.add_font(ARABIC).unwrap();
    let g = f.layout("سلام", FontId::DEFAULT, 16.0, None);
    let rects = g.selection_rects(0, 2);
    assert_eq!(rects.len(), 1);
    assert!(rects[0].width() > 0.0, "{:?}", rects[0]);
    // The first two letters are at the right
    assert!(rects[0].max.x > g.selection_rects(2, 4)[0].max.x);
    // From the Latin into the Arabic: the b and the space on the left, س at the far right
    let mixed = f.layout("ab سلام", FontId::DEFAULT, 16.0, None);
    let rects = mixed.selection_rects(1, 4);
    assert_eq!(rects.len(), 2, "{rects:?}");
    assert!(rects.iter().all(|r| r.width() > 0.0));
}

#[cfg(feature = "bidi")]
#[test]
fn a_right_to_left_paragraph_ends_with_its_punctuation_on_the_left() {
    let mut f = own_fonts();
    f.add_font(ARABIC).unwrap();
    let g = f.layout("سلام.", FontId::DEFAULT, 16.0, None);
    let spans = &g.rows[0].spans;
    assert!(spans[4][1] <= spans[0][0], "the full stop is left of the word: {spans:?}");
}

#[test]
fn long_paragraphs_wrap_with_every_glyph_on_one_row() {
    let mut f = own_fonts();
    let text = "word ".repeat(400);
    let g = f.layout(&text, FontId::DEFAULT, 14.0, Some(60.0));
    assert!(g.rows.len() > 100);
    assert_eq!(g.glyphs.len(), 1600, "each letter drawn once");
    let chars: usize = g.rows.iter().map(|r| r.spans.len()).sum();
    assert_eq!(chars, text.chars().count());
}

#[test]
fn fonts_loaded_from_the_system_are_left_alone_once_the_system_is_turned_off() {
    let mut f = Fonts::new();
    // As if the system's CJK font had been loaded for an earlier layout
    let cjk = Arc::new(Font::from_bytes(CJK, 0).unwrap());
    f.faces.push(Face::new(cjk));
    let loaded = f.faces.len() - 1;
    f.system_on = true;
    assert_eq!(f.face_for(f.families[0].faces[0], &['漢'], false), loaded);
    f.set_system_fonts(false);
    assert_ne!(f.face_for(f.families[0].faces[0], &['漢'], false), loaded);
}

#[test]
fn a_family_loaded_from_the_system_is_left_alone_once_the_system_is_turned_off() {
    let mut f = Fonts::new();
    // As if `load_family` had found the system's CJK font as a family of its own
    let cjk = Arc::new(Font::from_bytes(CJK, 0).unwrap());
    let name = cjk.info().family.clone();
    f.faces.push(Face::new(cjk));
    f.families.push(Family { name: name.clone(), faces: vec![f.faces.len() - 1] });
    let loaded = f.faces.len() - 1;
    let kept = FontId(f.families.len() - 1);
    f.system_on = true;
    assert_eq!(f.face_for(f.families[0].faces[0], &['漢'], false), loaded);
    f.set_system_fonts(false);
    assert_ne!(f.face_for(f.families[0].faces[0], &['漢'], false), loaded, "not a fallback");
    assert_eq!(f.load_family(&[&name]), None, "nor found by name");
    // Its FontId, kept from before, draws in the bundled font
    let default = f.layout("ab 漢", FontId::DEFAULT, 14.0, None);
    let g = f.layout("ab 漢", kept, 14.0, None);
    assert_eq!((g.glyphs, g.line_height), (default.glyphs, default.line_height));
    let styled = f.face_of_style(kept, 700, true);
    assert!(f.faces[styled].added, "bold and italic too");
    assert_eq!(f.line_height(kept, 14.0), f.line_height(FontId::DEFAULT, 14.0));
    // Added by the app, the same font is used
    f.add_font(CJK).unwrap();
    let added = f.faces.len() - 1;
    assert_eq!(f.face_for(f.families[0].faces[0], &['漢'], false), added);
    assert_eq!(f.load_family(&[&name]), Some(FontId(f.families.len() - 1)));
}

#[test]
fn a_layout_too_large_to_keep_is_made_but_not_kept() {
    let mut f = own_fonts();
    // Limits as the real ones, scaled down: a generation of 40 KB, one layout at most 8 KB
    f.layouts.budget = 40 << 10;
    f.layouts.one = 8 << 10;
    let big = "word ".repeat(400);
    let g = f.layout(&big, FontId::DEFAULT, 14.0, Some(400.0));
    assert!(!g.rows.is_empty(), "laid out all the same");
    assert!(f.layouts.recent.is_empty(), "past the size one layout may be");
    f.layout("small", FontId::DEFAULT, 14.0, None);
    assert_eq!(f.layouts.recent.len(), 1);
    // Many middling layouts move the older ones out by their size, not their count
    for i in 0..40 {
        f.layout(&format!("{i} {}", "word ".repeat(30)), FontId::DEFAULT, 14.0, Some(300.0));
    }
    assert!(f.layouts.recent_bytes <= 40 << 10);
    assert!(f.layouts.recent.len() < 40);
}

#[test]
fn a_full_atlas_leaves_new_glyphs_out_and_starts_again_at_the_next_frame() {
    let mut f = own_fonts();
    f.begin_frame();
    f.layout("before", FontId::DEFAULT, 14.0, None);
    // Fill every place in the atlas, at its largest
    while f.atlas.allocate(512, 512).is_some() {}
    while f.atlas.allocate(2, 2).is_some() {}
    let g = f.layout("after", FontId::DEFAULT, 14.0, None);
    assert_eq!(f.atlas.resets(), 0, "not emptied while the frame draws");
    assert!(f.atlas_full(), "so another frame is needed");
    assert!(g.glyphs.len() < 5, "glyphs not drawn before are left out: {:?}", g.glyphs);
    assert!(!f.layouts.recent.values().any(|(k, _)| k.text == "after"), "not kept");
    f.begin_frame();
    assert_eq!(f.atlas.resets(), 1);
    assert!(!f.atlas_full());
    let g = f.layout("after", FontId::DEFAULT, 14.0, None);
    assert_eq!(g.glyphs.len(), 5, "every letter drawn");
    assert!(g.glyphs.iter().all(|g| g.atlas[2] > g.atlas[0]));
}

#[test]
fn a_glyph_too_large_for_any_atlas_leaves_the_atlas_as_it_is() {
    let mut f = own_fonts();
    let small = f.layout("x", FontId::DEFAULT, 14.0, None);
    let (resets, generation) = (f.atlas.resets(), f.atlas.generation());
    // An underscore this size is wider than the largest atlas, but not past what is rasterized
    let huge = f.layout("_", FontId::DEFAULT, 10_000.0, None);
    assert!(huge.glyphs.iter().all(|g| g.atlas[2] == g.atlas[0]), "drawn as nothing");
    assert_eq!((f.atlas.resets(), f.atlas.generation()), (resets, generation), "not emptied or grown");
    assert_eq!(f.layout("x", FontId::DEFAULT, 14.0, None), small, "what was laid out is kept");
}

#[test]
fn glyphs_drawn_at_one_scale_are_kept_for_going_back_to_it() {
    let mut f = own_fonts();
    f.layout("scale", FontId::DEFAULT, 14.0, None);
    f.set_pixels_per_point(2.0);
    f.layout("scale", FontId::DEFAULT, 14.0, None);
    let drawn = f.glyphs.len();
    let generation = f.atlas.generation();
    f.set_pixels_per_point(1.0);
    f.layout("scale", FontId::DEFAULT, 14.0, None);
    assert_eq!(f.glyphs.len(), drawn, "nothing drawn again");
    assert_eq!(f.atlas.generation(), generation);
}

#[test]
fn a_ligature_is_never_split_between_lines() {
    let mut f = own_fonts();
    let one = f.layout("fi", FontId::DEFAULT, 40.0, None);
    // Noto Sans makes fi one glyph
    assert_eq!(one.glyphs.len(), 1);
    let narrow = f.layout("fi", FontId::DEFAULT, 40.0, Some(1.0));
    assert_eq!(narrow.rows.len(), 1, "both its characters stay with the glyph");
    assert_eq!(narrow.rows[0].spans.len(), 2);
}

#[test]
fn a_letter_and_its_accent_come_from_a_font_that_has_both() {
    let mut f = own_fonts();
    let only_a = f.add_font(include_bytes!("../tests/fonts/NotoSans-a-only.ttf")).unwrap();
    let primary = f.face_of(only_a);
    let full = f.face_of(FontId::DEFAULT);
    // The font asked for has the a but not the accent: Noto Sans has both
    assert_eq!(f.face_for(primary, &['a', '\u{0301}'], false), full);
    assert_eq!(f.face_for(primary, &['a'], false), primary);
    // A variation selector needn't be in the font
    assert_eq!(f.face_for(primary, &['a', '\u{FE0E}'], false), primary);
}

#[cfg(feature = "bidi")]
#[test]
fn a_space_where_a_line_wraps_between_right_to_left_words_stays_at_the_lines_end() {
    let mut f = own_fonts();
    f.add_font(ARABIC).unwrap();
    let whole = f.layout("ab سلام سلام", FontId::DEFAULT, 16.0, None);
    // Wrapped after the space between the two Arabic words
    let x = whole.rows[0].x[8];
    let wrapped = f.layout("ab سلام سلام", FontId::DEFAULT, 16.0, Some(x + 2.0));
    assert_eq!(wrapped.rows.len(), 2);
    let row = &wrapped.rows[0];
    assert_eq!(row.spans.len(), 8, "ab, a space, the first word and the space after it");
    let space = row.spans[7];
    let rightmost = row.spans.iter().map(|s| s[1]).fold(0.0, f32::max);
    assert!(space[1] >= rightmost - 0.01, "the trailing space is at the right, the line's end: {:?}", row.spans);
}

/// Whether everything drawn on `g`, and its underlines, lie inside its size: from 0 to `size.x`.
#[cfg(feature = "bidi")]
fn drawn_inside(g: &Galley, text: &str) -> bool {
    let chars: Vec<char> = text.chars().collect();
    let under = g.underline_rects(0, chars.len(), 16.0, |i| chars.get(i).copied());
    let inside = |r: &Rect| r.min.x >= -0.5 && r.max.x <= g.size.x + 0.5;
    g.glyphs.iter().all(|p| inside(&p.rect)) && g.decorations.iter().all(|d| inside(&d.rect)) && under.iter().all(inside)
}

#[cfg(feature = "bidi")]
#[test]
fn spaces_a_right_to_left_line_wraps_after_hang_off_its_left_and_never_widen_it() {
    let mut f = own_fonts();
    f.add_font(ARABIC).unwrap();
    let style = SpanStyle { underline: true, ..SpanStyle::new(FontId::DEFAULT, 16.0) };
    let whole = f.layout("سلام سلام", FontId::DEFAULT, 16.0, None);
    // Room for one word and part of the next: it wraps after the space
    let wrap = whole.size.x * 0.75;
    for text in [&format!("سلام{}سلام", " ".repeat(1000)), "سلام سلام"] {
        let g = f.layout_spans(&[(text, style)], Some(wrap));
        assert_eq!(g.rows.len(), 2, "{text:?}");
        assert!(g.size.x <= wrap, "{} > {wrap}", g.size.x);
        assert!(drawn_inside(&g, text), "{:?} {:?}", g.size, g.glyphs.iter().map(|p| p.rect).collect::<Vec<_>>());
        // The word starts the box at its left; carets, selections and clicks agree with where it is
        let row = &g.rows[0];
        let word = g.selection_rects(0, 4);
        assert_eq!(word.len(), 1);
        assert!(word[0].min.x.abs() < 0.01 && word[0].max.x <= g.size.x + 0.01, "{word:?}");
        assert!((row.x[0] - word[0].max.x).abs() < 0.01, "the first letter's caret is at its right");
        assert_eq!(g.char_under(vec2(word[0].center().x, row.y + 1.0)).map(|c| c < 4), Some(true));
        // The line's end, after its spaces, is left of the word
        assert!(row.x[row.x.len() - 1] <= 0.0, "{:?}", &row.x[row.x.len() - 3..]);
    }
}

#[cfg(feature = "bidi")]
#[test]
fn a_space_with_a_selector_where_a_line_wraps_goes_to_the_lines_end_as_a_space_does() {
    let mut f = own_fonts();
    f.add_font(ARABIC).unwrap();
    let style = SpanStyle { underline: true, ..SpanStyle::new(FontId::DEFAULT, 16.0) };
    let text = "ab سلام \u{FE0F}سلام";
    let whole = f.layout(text, FontId::DEFAULT, 16.0, None);
    // Wrapped after the space and its selector, before the second word
    let wrap = whole.rows[0].x[9] + 2.0;
    let g = f.layout_spans(&[(text, style)], Some(wrap));
    assert_eq!(g.rows.len(), 2);
    let row = &g.rows[0];
    assert_eq!(row.spans.len(), 9);
    let rightmost = row.spans[..7].iter().map(|s| s[1]).fold(0.0, f32::max);
    assert!(row.spans[7][0] >= rightmost - 0.01, "the space is at the line's end: {:?}", row.spans);
    assert!(g.size.x <= wrap, "{} > {wrap}", g.size.x);
    assert!(drawn_inside(&g, text));
    // Underlined under ab and the word, in one piece each
    let chars: Vec<char> = text.chars().collect();
    assert_eq!(g.underline_rects(0, chars.len(), 16.0, |i| chars.get(i).copied()).iter().filter(|r| r.max.y < g.rows[1].y).count(), 2);
}

#[test]
fn a_tab_takes_room_and_control_characters_draw_nothing() {
    let mut f = own_fonts();
    let plain = f.layout("ab", FontId::DEFAULT, 14.0, None);
    let tabbed = f.layout("a\tb", FontId::DEFAULT, 14.0, None);
    assert_eq!(tabbed.glyphs.len(), 2, "no box for the tab");
    let space = f.layout(" ", FontId::DEFAULT, 14.0, None).rows[0].x[1];
    assert!((tabbed.size.x - plain.size.x - space * 4.0).abs() < 0.5, "four spaces of room");
    let bell = f.layout("a\u{7}b", FontId::DEFAULT, 14.0, None);
    assert_eq!((bell.glyphs.len(), bell.size.x), (2, plain.size.x));
}

#[test]
fn a_tab_is_measured_in_its_own_span_and_only_where_there_is_one() {
    let mut f = own_fonts();
    // Many paragraphs in many spans, without a tab: nothing is measured for tabs
    let words: Vec<String> = (0..200).map(|i| format!("word {i}\n")).collect();
    let spans: Vec<(&str, SpanStyle)> = words.iter().map(|w| (w.as_str(), SpanStyle::new(FontId::DEFAULT, 14.0))).collect();
    f.layout_spans(&spans, None);
    assert_eq!(f.tabs_measured, 0);
    // Tabs in a larger span take four of its spaces, measured once for the span
    let small = SpanStyle::new(FontId::DEFAULT, 10.0);
    let large = SpanStyle::new(FontId::DEFAULT, 20.0);
    let plain = f.layout_spans(&[("a", small), ("bc", large)], None);
    let tabbed = f.layout_spans(&[("a", small), ("b\t\tc", large)], None);
    assert_eq!(f.tabs_measured, 1);
    let space = f.layout(" ", FontId::DEFAULT, 20.0, None).rows[0].x[1];
    assert!((tabbed.size.x - plain.size.x - space * 8.0).abs() < 0.5, "two tabs of four large spaces");
}

#[test]
fn finding_where_rows_break_looks_at_each_character_a_few_times() {
    // A row starting with many places to break between characters drawn as nothing: each break
    // tried looked again from the row's start for one with width, 1.8 s for 160,000 characters
    // (thirteenth review)
    let mut f = own_fonts();
    let mut text = "\u{0B}\u{01}".repeat(4000);
    text.push_str(&"a".repeat(400));
    let n = text.chars().count();
    let g = f.layout(&text, FontId::DEFAULT, 16.0, Some(100.0));
    assert!(g.rows.len() > 2, "the letters wrap");
    assert!(f.wrap_scanned <= 4 * n, "{} characters looked at for {n}", f.wrap_scanned);
}

#[test]
fn a_mark_after_a_tab_or_another_control_character_is_drawn_and_the_tab_keeps_its_room() {
    let mut f = own_fonts();
    let tabbed = f.layout("a\tb", FontId::DEFAULT, 14.0, None);
    let marked = f.layout("a\t\u{301}b", FontId::DEFAULT, 14.0, None);
    // The mark is its own character, not a second tab: one tab of room, and the mark drawn
    assert_eq!(marked.glyphs.len(), 3);
    assert!((marked.size.x - tabbed.size.x).abs() < 0.01, "{} {}", marked.size.x, tabbed.size.x);
    let bell = f.layout("a\u{7}\u{301}b", FontId::DEFAULT, 14.0, None);
    assert_eq!(bell.glyphs.len(), 3, "the mark after a bell is drawn");
}

#[test]
fn a_tab_is_selected_and_found_where_it_takes_room() {
    let mut f = own_fonts();
    let g = f.layout_spans(&[("a\tb", SpanStyle { underline: true, ..style(14.0) })], None);
    let x = &g.rows[0].x;
    assert_eq!(g.selection_rects(0, 3).len(), 1, "no hole at the tab: {:?}", g.rows[0].spans);
    assert_eq!(g.char_under(vec2((x[1] + x[2]) * 0.5, 5.0)), Some(1));
    assert_eq!(g.decorations.len(), 1, "one underline, under the tab too");
}

/// Noto Sans with its combining acute (U+0301) left out of GDEF's marks (the range of marks
/// holding it, as class 0) and `advance` units wide: a glyph GPOS still places on its letter,
/// which keeps its advance, as HarfBuzz keeps it.
fn with_unclassed_acute(advance: u16) -> Vec<u8> {
    let mut out = DEFAULT_FONT.to_vec();
    let acute = fabric_font::Font::from_bytes(DEFAULT_FONT, 0).unwrap().glyph_index('\u{301}');
    let u16_at = |at: usize| u16::from_be_bytes([out[at], out[at + 1]]) as usize;
    let tables = u16_at(4);
    let table = |tag: &[u8; 4]| {
        let r = (0..tables).map(|i| 12 + i * 16).find(|&r| &DEFAULT_FONT[r..r + 4] == tag).expect("the table");
        u32::from_be_bytes(DEFAULT_FONT[r + 8..r + 12].try_into().unwrap()) as usize
    };
    let gdef = table(b"GDEF");
    let classes = gdef + u16_at(gdef + 4);
    assert_eq!(u16_at(classes), 2, "a class definition of ranges");
    let range = (0..u16_at(classes + 2)).map(|k| classes + 4 + 6 * k).find(|&r| (u16_at(r)..=u16_at(r + 2)).contains(&(acute as usize))).expect("the acute's range");
    assert_eq!(u16_at(range + 4), 3, "marks");
    out[range + 4..range + 6].copy_from_slice(&0u16.to_be_bytes());
    let metric = table(b"hmtx") + 4 * acute as usize;
    out[metric..metric + 2].copy_from_slice(&advance.to_be_bytes());
    out
}

#[test]
fn a_glyph_placed_on_another_that_keeps_its_advance_is_covered_by_its_characters() {
    let mut f = own_fonts();
    let font = f.add_font(&with_unclassed_acute(600)).unwrap();
    let g = f.layout_spans(&[("q\u{301}b", SpanStyle { underline: true, ..SpanStyle::new(font, 20.0) })], None);
    let row = &g.rows[0];
    // The acute takes room after the q, and the q's characters cover it: no hole before the b
    assert!(row.spans.windows(2).all(|w| (w[0][1] - w[1][0]).abs() < 0.01), "{:?}", row.spans);
    assert_eq!(g.selection_rects(0, 3).len(), 1);
    assert_eq!(g.char_under(vec2(row.x[2] - 1.0, 5.0)), Some(1));
    assert_eq!(g.decorations.len(), 1, "one underline");
    // Its end caret is where the text ends
    let alone = f.layout("q\u{301}", font, 20.0, None);
    assert!((alone.rows[0].x[2] - alone.size.x).abs() < 0.01, "{:?} {}", alone.rows[0].x, alone.size.x);
}

#[test]
fn a_thickened_glyph_placed_on_another_takes_more_room_too() {
    let mut f = own_fonts();
    let font = f.add_font(&with_unclassed_acute(600)).unwrap();
    let plain = f.layout("q\u{301}", font, 20.0, None);
    let heavy = f.layout_spans(&[("q\u{301}", SpanStyle { weight: 700, ..SpanStyle::new(font, 20.0) })], None);
    // Both glyphs have advances, so both are thickened (as HarfBuzz emboldens them)
    let more = heavy.size.x - plain.size.x;
    assert!((more - 2.0 * 20.0 * SYNTHETIC_BOLD).abs() < 0.01, "{more}");
}

/// Noto Sans with its GSUB, GPOS and GDEF replaced by one lookup of `kind` under `feature`, for
/// any script: `subtable` (its offsets from its own start).
fn with_one_lookup(table: &[u8; 4], feature: &[u8; 4], kind: u16, subtable: &[u16]) -> Vec<u8> {
    let words = |w: &[u16]| w.iter().flat_map(|v| v.to_be_bytes()).collect::<Vec<u8>>();
    // Header, script list (DFLT), feature list, lookup list, then the subtable
    let mut layout = words(&[1, 0, 10, 30, 44, 1]);
    layout.extend(b"DFLT");
    layout.extend(words(&[8, 4, 0, 0, 0xffff, 1, 0, 1]));
    layout.extend(feature);
    layout.extend(words(&[8, 0, 1, 0, 1, 4, kind, 0, 1, 8]));
    layout.extend(words(subtable));
    let u16_at = |at: usize| u16::from_be_bytes([DEFAULT_FONT[at], DEFAULT_FONT[at + 1]]) as usize;
    let u32_at = |at: usize| u32::from_be_bytes(DEFAULT_FONT[at..at + 4].try_into().unwrap()) as usize;
    let mut tables: Vec<([u8; 4], Vec<u8>)> = (0..u16_at(4))
        .map(|i| 12 + i * 16)
        .map(|r| (DEFAULT_FONT[r..r + 4].try_into().unwrap(), DEFAULT_FONT[u32_at(r + 8)..u32_at(r + 8) + u32_at(r + 12)].to_vec()))
        .filter(|(tag, _)| ![*b"GSUB", *b"GPOS", *b"GDEF"].contains(tag))
        .collect();
    tables.push((*table, layout));
    tables.sort_by_key(|t| t.0);
    let mut out = DEFAULT_FONT[0..4].to_vec();
    out.extend(words(&[tables.len() as u16, 0, 0, 0]));
    let mut at = 12 + 16 * tables.len();
    for (tag, data) in &tables {
        out.extend(tag);
        out.extend([0; 4]);
        out.extend((at as u32).to_be_bytes());
        out.extend((data.len() as u32).to_be_bytes());
        at += data.len().next_multiple_of(4);
    }
    for (_, data) in &tables {
        out.extend(data);
        out.resize(out.len().next_multiple_of(4), 0);
    }
    out
}

#[test]
fn a_character_drawn_as_nothing_that_a_font_draws_takes_its_room_alone() {
    // A font's ccmp makes ZWSP an a: drawn, so it takes the a's room, and the joiners after it,
    // drawn as nothing, sit at its end. Each took the whole room again, past the a and the
    // text's width, and over the b after them (thirteenth review)
    let noto = fabric_font::Font::from_bytes(DEFAULT_FONT, 0).unwrap();
    let (zwsp, a) = (noto.glyph_index('\u{200B}'), noto.glyph_index('a'));
    assert!(zwsp != 0 && a != 0);
    let mut f = own_fonts();
    let font = f.add_font(&with_one_lookup(b"GSUB", b"ccmp", 1, &[2, 8, 1, a, 1, 1, zwsp])).unwrap();
    for text in ["\u{200B}\u{200C}", "\u{200B}\u{200C}\u{200C}b", "\u{200B}\u{FE0F}", "\u{200D}\u{200B}\u{200C}"] {
        let g = f.layout_spans(&[(text, SpanStyle { underline: true, ..SpanStyle::new(font, 16.0) })], None);
        let row = &g.rows[0];
        // The ZWSP is drawn, so has width (in a cluster after a ZWJ too); the others drawn as nothing have none
        for (k, c) in text.chars().enumerate().filter(|&(_, c)| c != 'b') {
            assert_eq!(row.spans[k][1] - row.spans[k][0] > 1.0, c == '\u{200B}', "{text:?}: {:?}", row.spans);
        }
        assert!(row.spans.windows(2).all(|w| w[1][0] >= w[0][1] - 0.01), "{text:?}: nothing overlaps: {:?}", row.spans);
        assert!(row.spans.iter().flatten().chain(&row.x).all(|&x| (-0.01..=g.size.x + 0.01).contains(&x)), "{text:?}: within the width {}: {:?} {:?}", g.size.x, row.spans, row.x);
        assert!(g.decorations.iter().all(|d| d.rect.max.x <= g.size.x + 0.01), "{text:?}: underlined within the width");
        let n = text.chars().count();
        assert!((g.caret_pos(n).x - g.size.x).abs() < 0.01, "{text:?}: the end caret is at the text's end");
    }
}

#[test]
fn a_font_that_takes_more_than_a_glyphs_advance_off_it_never_moves_the_pen_back() {
    // GPOS takes 1,500 units off each a, 960 more than it has: the text went left of 0, its
    // characters, carets and underline too, with no width, and never wrapped (thirteenth review)
    let noto = fabric_font::Font::from_bytes(DEFAULT_FONT, 0).unwrap();
    let a = noto.glyph_index('a');
    let mut f = own_fonts();
    let font = f.add_font(&with_one_lookup(b"GPOS", b"kern", 1, &[1, 8, 4, (-1500i16) as u16, 1, 1, a])).unwrap();
    let style = SpanStyle { underline: true, ..SpanStyle::new(font, 16.0) };
    for (text, wrap) in [("ab", None), ("ba", None), ("aaab", Some(20.0)), ("a b", Some(5.0)), ("bb bb bb", Some(25.0))] {
        let g = f.layout_spans(&[(text, style)], wrap);
        let chars: Vec<char> = text.chars().collect();
        for row in &g.rows {
            // (A space at a row's end hangs past it)
            let letters = (0..row.spans.len()).filter(|&k| chars[row.char_start + k] != ' ');
            let inside = |x: f32| (-0.01..=g.size.x + 0.01).contains(&x);
            assert!(letters.clone().all(|k| inside(row.spans[k][0]) && inside(row.spans[k][1]) && inside(row.x[k])), "{text:?}: within 0..{}: {:?} {:?}", g.size.x, row.spans, row.x);
            assert!(row.x.windows(2).all(|w| w[1] >= w[0] - 0.01), "{text:?}: carets rise: {:?}", row.x);
        }
        assert!(g.decorations.iter().all(|d| d.rect.min.x >= -0.01 && d.rect.max.x <= g.size.x + 0.01), "{text:?}: underlined within the width");
        assert!(g.glyphs.iter().all(|p| p.rect.max.x > 0.0), "{text:?}: no glyph left of the text");
        if text == "bb bb bb" {
            assert_eq!(g.rows.len(), 3, "it wraps");
        }
    }
}

#[test]
fn an_edited_galley_is_asked_about_without_panicking() {
    // Rows are the app's to change: char_at indexed the first row of none, and caret_pos took
    // one from a row's carets when it had none (thirteenth review)
    let mut f = own_fonts();
    let g = f.layout("ab\ncd", FontId::DEFAULT, 16.0, None);
    let mut none = g.clone();
    none.rows.clear();
    assert_eq!(none.char_at(vec2(1.0, 1.0)), 0);
    assert_eq!(none.caret_pos(1), Vec2::ZERO);
    assert_eq!(none.char_under(vec2(1.0, 1.0)), None);
    assert!(none.selection_rects(0, 5).is_empty() && none.underline_rects(0, 5, 16.0, |_| None).is_empty());
    let mut bare = g.clone();
    for row in &mut bare.rows {
        row.x.clear();
        row.spans.clear();
    }
    let second = &bare.rows[1];
    let y = second.y + 1.0;
    assert_eq!(bare.char_at(vec2(1.0, y)), second.char_start);
    assert_eq!(bare.caret_pos(4), vec2(0.0, second.y));
    assert_eq!(bare.char_under(vec2(1.0, y)), None);
    assert!(bare.selection_rects(0, 5).is_empty() && bare.underline_rects(0, 5, 16.0, |_| None).is_empty());
    // A row moved as far along as an index goes: its characters past it are at the last
    let mut far = f.layout("ab\ncde", FontId::DEFAULT, 16.0, None);
    far.rows[1].char_start = usize::MAX - 1;
    let y = far.rows[1].y + 1.0;
    let mid = |k: usize| (far.rows[1].spans[k][0] + far.rows[1].spans[k][1]) * 0.5;
    assert_eq!(far.char_at(vec2(1000.0, y)), usize::MAX);
    assert_eq!((far.char_under(vec2(mid(0), y)), far.char_under(vec2(mid(2), y))), (Some(usize::MAX - 1), Some(usize::MAX)));
    assert_eq!(far.selection_rects(usize::MAX - 1, usize::MAX).len(), 1);
    assert_eq!(far.underline_rects(usize::MAX - 1, usize::MAX, 16.0, |_| Some('c')).len(), 1);
}

#[test]
fn a_mark_on_a_space_at_a_lines_end_is_part_of_its_width() {
    let mut f = own_fonts();
    // A trailing space takes no width, but one carrying a mark is drawn
    let spaced = f.layout("ab ", FontId::DEFAULT, 20.0, None);
    assert!((spaced.size.x - spaced.rows[0].x[2]).abs() < 0.01);
    let marked = f.layout("ab \u{301}", FontId::DEFAULT, 20.0, None);
    assert!((marked.size.x - marked.rows[0].x[4]).abs() < 0.01, "{} {:?}", marked.size.x, marked.rows[0].x);
}

#[test]
fn a_line_breaks_after_a_space_carrying_a_mark_and_never_leaves_it_hanging() {
    let mut f = own_fonts();
    let plain = f.layout("aaaa bbbb", FontId::DEFAULT, 20.0, None);
    let marked = "aaaa \u{301}bbbb";
    let whole = f.layout(marked, FontId::DEFAULT, 20.0, None);
    // Too narrow for the last two b's: each wraps after its space, not inside the word after it
    let wrap = whole.rows[0].x[8];
    let starts = |g: &Galley| g.rows.iter().map(|r| r.char_start).collect::<Vec<_>>();
    assert_eq!(starts(&f.layout("aaaa bbbb", FontId::DEFAULT, 20.0, Some(plain.rows[0].x[7]))), [0, 5]);
    assert_eq!(starts(&f.layout(marked, FontId::DEFAULT, 20.0, Some(wrap))), [0, 6]);
    // Too narrow for the space and its mark after the a's: drawn, so they don't hang past the
    // width as a space does, but go to the next line
    let wrap = (whole.rows[0].x[4] + whole.rows[0].x[6]) * 0.5;
    let narrow = f.layout(marked, FontId::DEFAULT, 20.0, Some(wrap));
    assert_eq!(narrow.rows[1].char_start, 4, "{:?}", starts(&narrow));
    assert!(narrow.size.x <= wrap, "{} > {wrap}", narrow.size.x);
}

#[test]
fn a_mark_on_a_space_or_a_tab_comes_from_a_font_that_has_it() {
    let mut f = own_fonts();
    let only_a = f.add_font(include_bytes!("../tests/fonts/NotoSans-a-only.ttf")).unwrap();
    let (primary, full) = (f.face_of(only_a), f.face_of(FontId::DEFAULT));
    let acute = f.faces[full].font.glyph_index('\u{301}');
    for text in ["a \u{301}", "a\t\u{301}"] {
        f.glyphs.clear();
        f.layout(text, only_a, 20.0, None);
        // The font asked for has neither: Noto Sans's acute, not a box for it
        assert!(f.glyphs.keys().any(|k| (k.face, k.glyph) == (full, acute)), "{text:?}");
        assert!(!f.glyphs.keys().any(|k| (k.face, k.glyph) == (primary, 0)), "{text:?}");
    }
}

#[test]
fn a_space_with_a_joiner_or_selector_is_a_space_at_a_lines_end() {
    let mut f = own_fonts();
    let under = SpanStyle { underline: true, ..style(20.0) };
    let spaced = f.layout_spans(&[("ab ", under)], None);
    for text in ["ab \u{200D}", "ab \u{FE0F}"] {
        let g = f.layout_spans(&[(text, under)], None);
        assert_eq!(g.size.x, spaced.size.x, "no width for it: {text:?}");
        assert_eq!(g.decorations.len(), 1);
        assert_eq!(g.decorations[0].rect.max.x, g.rows[0].x[2], "no underline under it: {text:?}");
        assert_eq!(g.text_ends, [[0, 4, 2]]);
    }
}

#[test]
fn a_space_joined_to_a_letter_is_part_of_it_at_a_lines_end() {
    let mut f = own_fonts();
    let text = "a\u{200D} ";
    let g = f.layout_spans(&[(text, SpanStyle { underline: true, ..style(20.0) })], None);
    // One cluster, the a and the space it's joined to: underlined whole, and as wide
    let end = g.rows[0].x[3];
    assert_eq!(g.text_ends, [[0, 3, 3]]);
    assert_eq!(g.size.x, end);
    assert_eq!(g.decorations[0].rect.max.x, end);
}

#[test]
fn underlines_end_where_the_text_does_on_rows_the_layout_has_not_noted() {
    let mut f = own_fonts();
    for text in ["ab \u{200D}", "ab \u{301}", "a\u{200D} ", "ab  "] {
        let mut g = f.layout_spans(&[(text, SpanStyle { underline: true, ..style(20.0) })], None);
        let chars: Vec<char> = text.chars().collect();
        let noted = g.underline_rects(0, chars.len(), 20.0, |i| chars.get(i).copied());
        g.text_ends.clear();
        assert_eq!(g.underline_rects(0, chars.len(), 20.0, |i| chars.get(i).copied()), noted, "{text:?}");
        assert_eq!(noted, g.decorations.iter().map(|d| d.rect).collect::<Vec<_>>(), "{text:?}");
    }
}

#[test]
fn a_line_may_break_after_an_ideograph_with_a_selector() {
    let mut f = own_fonts();
    f.add_font(CJK).unwrap();
    let text = "漢\u{FE00}ab";
    let whole = f.layout(text, FontId::DEFAULT, 20.0, None);
    // Too narrow for the b: the ab go to the next line together, as after the ideograph alone
    let g = f.layout(text, FontId::DEFAULT, 20.0, Some(whole.rows[0].x[3] + 1.0));
    assert_eq!(g.rows.iter().map(|r| r.char_start).collect::<Vec<_>>(), [0, 2]);
}

/// Whether any two of `glyphs` (those drawn) share texels, other than the same place twice (a
/// letter drawn again).
fn shared_texels(glyphs: &[PlacedGlyph]) -> Option<([u32; 4], [u32; 4])> {
    let drawn: Vec<[u32; 4]> = glyphs.iter().map(|g| g.atlas).filter(|a| a[2] > a[0]).collect();
    for (i, a) in drawn.iter().enumerate() {
        for b in &drawn[..i] {
            if !(a == b || a[2] <= b[0] || b[2] <= a[0] || a[3] <= b[1] || b[3] <= a[1]) {
                return Some((*a, *b));
            }
        }
    }
    None
}

#[test]
fn text_drawn_earlier_in_a_frame_keeps_its_places_when_the_atlas_fills() {
    let mut f = own_fonts();
    f.begin_frame();
    let hello = f.layout("Hello", FontId::DEFAULT, 14.0, None);
    // Letters this size need more room than even the largest atlas has
    let big = f.layout("ABCDEFGHIJKLMNOPQRSTUVWXYZ", FontId::DEFAULT, 1500.0, None);
    assert_eq!(f.atlas.resets(), 0, "not emptied while the frame draws");
    assert!(f.atlas_full());
    let both: Vec<PlacedGlyph> = hello.glyphs.iter().chain(&big.glyphs).copied().collect();
    assert_eq!(shared_texels(&both), None, "no place of Hello's given to another glyph");
    assert!(big.glyphs.len() < 26, "the letters with no room are left out");
    assert_eq!(f.layout("Hello", FontId::DEFAULT, 14.0, None), hello, "Hello is kept as it is");
}

#[test]
fn clusters_hold_a_letter_and_what_is_drawn_with_it() {
    let chars: Vec<char> = "e\u{0301}👍🏽🇺🇸a".chars().collect();
    assert_eq!(cluster_starts(&chars), vec![0, 0, 2, 2, 4, 4, 6]);
}

// --- Rich text -----------------------------------------------------------------------------

const BOLD: &[u8] = include_bytes!("../tests/fonts/NotoSans-Bold-test.ttf");
const ITALIC: &[u8] = include_bytes!("../tests/fonts/NotoSans-Italic-test.ttf");

fn style(size: f32) -> SpanStyle {
    SpanStyle::new(FontId::DEFAULT, size)
}

fn bold(size: f32) -> SpanStyle {
    SpanStyle { weight: 700, ..style(size) }
}

/// The text each row holds, from the spans laid out.
fn row_texts(g: &Galley, text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    g.rows.iter().map(|r| chars[r.char_start..r.char_start + r.spans.len()].iter().collect()).collect()
}

#[test]
fn plain_text_is_laid_out_as_one_span_of_its_font() {
    let mut f = own_fonts();
    let plain = f.layout("hello world\nagain", FontId::DEFAULT, 14.0, Some(50.0));
    let spans = f.layout_spans(&[("hello world\nagain", style(14.0))], Some(50.0));
    assert_eq!(plain, spans);
    assert!(plain.glyphs.iter().all(|g| g.span == 0) && plain.decorations.is_empty());
    assert!(plain.rows.iter().all(|r| r.height == plain.line_height), "every row the font's height");
    // Kept as one layout: the second asks for the same
    assert_eq!(f.layouts.recent.len(), 1);
}

#[test]
fn spans_are_shaped_at_their_own_sizes_on_one_baseline() {
    let mut f = own_fonts();
    let g = f.layout_spans(&[("ab", style(14.0)), ("cd", style(28.0))], None);
    assert_eq!(g.rows.len(), 1);
    assert_eq!(g.glyphs.iter().map(|g| g.span).collect::<Vec<_>>(), vec![0, 0, 1, 1]);
    let (small, big) = (g.glyphs[0].rect, g.glyphs[2].rect);
    assert!(big.height() > small.height() * 1.6, "{small:?} {big:?}");
    // a and c sit on the same baseline, the row as tall as the larger span
    assert!((small.max.y - big.max.y).abs() <= 1.0, "{small:?} {big:?}");
    assert!((g.rows[0].height - f.line_height(FontId::DEFAULT, 28.0)).abs() < 0.01);
    assert!(g.rows[0].baseline > g.rows[0].y + 20.0);
    // The second span's characters are wider, at twice the size
    let x = &g.rows[0].x;
    assert!(x[3] - x[2] > (x[1] - x[0]) * 1.6, "{x:?}");
    // A row of small text after a line break is as tall as its own text
    let two = f.layout_spans(&[("big\n", style(28.0)), ("small", style(14.0))], None);
    assert_eq!(two.rows.len(), 2);
    assert!((two.rows[1].y - two.rows[0].height).abs() < 0.01);
    assert!((two.rows[1].height - f.line_height(FontId::DEFAULT, 14.0)).abs() < 0.01);
    assert!((two.size.y - two.rows[0].height - two.rows[1].height).abs() < 0.01);
}

#[test]
fn weights_and_slants_are_matched_as_css_matches_them() {
    let faces = [(100, false), (300, false), (400, false), (500, false), (700, false), (900, false), (400, true)];
    let pick = |w, i| faces[best_style(&faces, w, i).unwrap()];
    assert_eq!(pick(400, false), (400, false));
    assert_eq!(pick(450, false), (500, false), "up to 500 first");
    assert_eq!(pick(600, false), (700, false), "bolder, heavier first");
    assert_eq!(pick(200, false), (100, false), "lighter, lighter first");
    assert_eq!(pick(700, true), (400, true), "the slant asked for comes before the weight");
    let few = [(400, false), (900, false)];
    assert_eq!(few[best_style(&few, 500, false).unwrap()], (400, false), "500 missing: lighter before heavier");
    assert_eq!(few[best_style(&few, 300, false).unwrap()], (400, false), "nothing lighter: the next heavier");
}

/// `font` with its weight (the OS/2 table's weight class) changed to `weight`.
#[cfg(feature = "system-fonts")]
fn with_weight(font: &[u8], weight: u16) -> Vec<u8> {
    let mut out = font.to_vec();
    let tables = u16::from_be_bytes([font[4], font[5]]) as usize;
    let os2 = (0..tables).map(|i| 12 + i * 16).find(|&r| &font[r..r + 4] == b"OS/2").expect("an OS/2 table");
    let at = u32::from_be_bytes(font[os2 + 8..os2 + 12].try_into().unwrap()) as usize + 4;
    out[at..at + 2].copy_from_slice(&weight.to_be_bytes());
    out
}

#[cfg(feature = "system-fonts")]
#[test]
fn an_installed_face_of_the_very_weight_asked_for_wins_over_a_loaded_one_near_it() {
    let files = MemoryFontFiles::new();
    files.add("/fonts/NotoSans-650.ttf", with_weight(BOLD, 650));
    let mut f = fonts_with_system(files);
    // Bold loaded, 50 from the 650 asked for: the installed 650 is nearer still
    f.add_face(BOLD).unwrap();
    let face = f.face_of_style(FontId::DEFAULT, 650, false);
    assert_eq!((f.faces[face].weight, f.faces[face].added), (650, false));
    // The very weight loaded is used without looking further
    let bold = f.face_of_style(FontId::DEFAULT, 700, false);
    assert_eq!((f.faces[bold].weight, f.faces[bold].added), (700, true));
}

#[test]
fn a_familys_bold_and_italic_faces_are_chosen_by_weight_and_slant() {
    let mut f = own_fonts();
    let regular = f.face_of(FontId::DEFAULT);
    assert_eq!(f.add_face(BOLD).unwrap(), FontId::DEFAULT, "Noto Sans Bold joins Noto Sans");
    assert_eq!(f.add_face(ITALIC).unwrap(), FontId::DEFAULT);
    let bold_face = f.face_of_style(FontId::DEFAULT, 700, false);
    let italic_face = f.face_of_style(FontId::DEFAULT, 400, true);
    assert_eq!((f.faces[bold_face].weight, f.faces[bold_face].italic), (700, false));
    assert_eq!((f.faces[italic_face].weight, f.faces[italic_face].italic), (400, true));
    assert_eq!(f.face_of_style(FontId::DEFAULT, 600, false), bold_face);
    assert_eq!(f.face_of_style(FontId::DEFAULT, 300, false), regular);
    assert_eq!(f.face_of(FontId::DEFAULT), regular, "regular text keeps the regular face");
    // Nothing drawn by hand with real faces, but bold italic thickens the italic face
    assert_eq!(f.synthetic(bold_face, 700, false), 0);
    assert_eq!(f.synthetic(italic_face, 700, true), SYNTH_BOLD);
    // Bold text is drawn from it: wider than regular, and none of it thickened by hand
    let plain = f.layout("Bold", FontId::DEFAULT, 20.0, None);
    let heavy = f.layout_spans(&[("Bold", bold(20.0))], None);
    assert!(heavy.size.x > plain.size.x);
    assert!(f.glyphs.keys().all(|k| k.synth == 0));
    // A font of its own stays one
    let other = f.add_font(include_bytes!("../tests/fonts/NotoSans-a-only.ttf")).unwrap();
    assert_ne!(other, FontId::DEFAULT);
}

#[test]
fn without_a_bold_or_italic_face_the_regular_one_is_thickened_or_slanted() {
    let mut f = own_fonts();
    let plain = f.layout("Bold", FontId::DEFAULT, 20.0, None);
    let heavy = f.layout_spans(&[("Bold", bold(20.0))], None);
    assert_eq!(heavy.glyphs.len(), 4);
    assert!(heavy.size.x > plain.size.x, "thickened letters take more room");
    assert!(f.glyphs.keys().any(|k| k.synth == SYNTH_BOLD));
    let slanted = f.layout_spans(&[("I", SpanStyle { italic: true, ..style(40.0) })], None);
    let upright = f.layout("I", FontId::DEFAULT, 40.0, None);
    assert!(f.glyphs.keys().any(|k| k.synth == SYNTH_ITALIC));
    assert!(slanted.glyphs[0].rect.width() > upright.glyphs[0].rect.width() + 2.0, "the I leans: {:?} {:?}", slanted.glyphs[0].rect, upright.glyphs[0].rect);
}

#[test]
fn lines_break_across_spans_and_keep_their_text_in_order() {
    let mut f = own_fonts();
    let spans = [("Run ", style(14.0)), ("cargo test", SpanStyle { background: true, ..style(14.0) }), (" or see ", style(14.0)), ("the docs", SpanStyle { underline: true, ..style(14.0) }), (" now", bold(14.0))];
    let text: String = spans.iter().map(|s| s.0).collect();
    let whole = f.layout_spans(&spans, None);
    assert_eq!(whole.rows.len(), 1);
    let narrow = f.layout_spans(&spans, Some(whole.size.x * 0.4));
    assert!(narrow.rows.len() >= 3, "{:?}", row_texts(&narrow, &text));
    assert_eq!(row_texts(&narrow, &text).concat(), text, "every character once, in order");
    // Rows break at spaces, inside spans and between them
    for (i, row) in narrow.rows.iter().enumerate().skip(1) {
        let before: Vec<char> = text.chars().collect();
        assert_eq!(before[row.char_start - 1], ' ', "row {i} starts after a space");
    }
    // Glyphs come in their spans' order
    let order: Vec<u32> = narrow.glyphs.iter().map(|g| g.span).collect();
    assert!(order.windows(2).all(|w| w[0] <= w[1]), "{order:?}");
}

#[test]
fn decorations_follow_their_spans_onto_each_row() {
    let mut f = own_fonts();
    let link = SpanStyle { underline: true, ..style(14.0) };
    let g = f.layout_spans(&[("see ", style(14.0)), ("the docs", link), (" or ", style(14.0)), ("code", SpanStyle { background: true, strikethrough: true, ..style(14.0) })], None);
    let kinds: Vec<(u32, DecorationKind)> = g.decorations.iter().map(|d| (d.span, d.kind)).collect();
    assert_eq!(kinds, vec![(1, DecorationKind::Underline), (3, DecorationKind::Background), (3, DecorationKind::Strikethrough)]);
    let under = g.decorations[0].rect;
    let row = &g.rows[0];
    assert_eq!((under.min.x, under.max.x), (row.x[4], row.x[12]), "under the whole link, spaces within it too");
    assert!(under.min.y > row.baseline && under.max.y < row.y + row.height, "below the baseline, on its row");
    let bg = g.decorations[1].rect;
    assert!(bg.min.y >= row.y && bg.max.y <= row.y + row.height + 0.01 && bg.width() > 10.0);
    // Wrapped inside the link: a piece on each row, none under the space it wrapped at
    let wrapped = f.layout_spans(&[("see ", style(14.0)), ("the docs", link)], Some(row.x[9]));
    assert_eq!(wrapped.rows.len(), 2);
    let pieces: Vec<&Decoration> = wrapped.decorations.iter().collect();
    assert_eq!(pieces.len(), 2);
    assert!(pieces[0].rect.max.x <= wrapped.rows[0].x[7] + 0.01, "stops before the space: {:?}", pieces[0]);
    assert!(pieces[1].rect.min.y > pieces[0].rect.max.y);
}

#[test]
fn a_character_is_found_under_a_point_only_where_it_is_drawn() {
    let mut f = own_fonts();
    let g = f.layout("ab cd", FontId::DEFAULT, 14.0, None);
    let x = &g.rows[0].x;
    assert_eq!(g.char_under(vec2((x[3] + x[4]) * 0.5, 5.0)), Some(3));
    assert_eq!(g.char_under(vec2(x[5] + 10.0, 5.0)), None, "past the line's end");
    assert_eq!(g.char_under(vec2(x[1], g.size.y + 5.0)), None, "below the text");
}

#[test]
fn rich_layouts_are_kept_and_told_apart_by_style() {
    let mut f = own_fonts();
    let a = f.layout_spans(&[("one ", style(14.0)), ("two", bold(14.0))], None);
    let again = f.layout_spans(&[("one ", style(14.0)), ("two", bold(14.0))], None);
    assert_eq!(a, again);
    assert_eq!(f.layouts.recent.len(), 1);
    // The same text split differently, or styled differently, is laid out on its own
    f.layout_spans(&[("one two", style(14.0))], None);
    f.layout_spans(&[("one ", style(14.0)), ("two", SpanStyle { underline: true, ..bold(14.0) })], None);
    assert_eq!(f.layouts.recent.len(), 3);
    // Nothing at all is an empty row
    let none = f.layout_spans(&[], None);
    assert_eq!((none.rows.len(), none.glyphs.len()), (1, 0));
}

#[cfg(feature = "arabic")]
#[test]
fn arabic_letters_join_across_a_change_of_decoration_only() {
    let mut f = own_fonts();
    f.add_font(ARABIC).unwrap();
    let whole = f.layout_spans(&[("سلام", style(16.0))], None);
    // The lam ends one span and joins the alef starting the next, underlined
    let split = f.layout_spans(&[("سل", style(16.0)), ("ام", SpanStyle { underline: true, ..style(16.0) })], None);
    let drawn = |g: &Galley| g.glyphs.iter().map(|g| g.atlas).collect::<Vec<_>>();
    assert_eq!(drawn(&split), drawn(&whole), "the same letter forms as the word in one span");
    assert_eq!(split.size.x, whole.size.x);
    // Each glyph is still its own span's, and only the second is underlined
    let mut spans: Vec<u32> = split.glyphs.iter().map(|g| g.span).collect();
    spans.sort();
    assert_eq!(spans, vec![0, 0, 1, 1]);
    assert_eq!(split.decorations.iter().map(|d| (d.span, d.kind)).collect::<Vec<_>>(), vec![(1, DecorationKind::Underline)]);
}

#[cfg(feature = "bidi")]
#[test]
fn right_to_left_text_in_a_span_of_its_own_still_runs_right_to_left() {
    let mut f = own_fonts();
    f.add_font(ARABIC).unwrap();
    let g = f.layout_spans(&[("ab ", style(16.0)), ("سلام", SpanStyle { underline: true, ..style(20.0) })], None);
    let x = &g.rows[0].x;
    assert!(x[0] < x[1] && x[1] < x[2], "the Latin runs right: {x:?}");
    assert!(x[3] > x[6], "the Arabic runs left after it: {x:?}");
    assert_eq!(g.char_at(vec2(x[4], 5.0)), 4);
    // Its underline is one piece under the whole word
    assert_eq!(g.decorations.len(), 1);
    let u = g.decorations[0].rect;
    let word = g.selection_rects(3, 7)[0];
    assert!((u.min.x - word.min.x).abs() < 0.01 && (u.max.x - word.max.x).abs() < 0.01, "{u:?} {word:?}");
}

#[test]
fn a_family_is_picked_from_a_stack_as_css_does() {
    let mut f = own_fonts();
    let cjk = f.add_font(CJK).unwrap();
    // The first family there is wins; generic sans serif is the default font
    assert_eq!(f.load_family(&["Missing Font", "noto sans cjk jp", "Noto Sans"]), Some(cjk));
    assert_eq!(f.load_family(&["Noto Sans", "Noto Sans CJK JP"]), Some(FontId::DEFAULT));
    assert_eq!(f.load_family(&["Missing Font", "system-ui", "Noto Sans CJK JP"]), None);
    assert_eq!(f.load_family(&["Missing Font"]), None);
    assert_eq!(f.load_family(&[]), None);
    // A galley says which font it was laid out in
    assert_eq!(f.layout("漢", cjk, 14.0, None).font, cjk);
    assert_eq!(f.layout("a", FontId::DEFAULT, 14.0, None).font, FontId::DEFAULT);
}

#[test]
fn a_frame_needing_more_than_an_atlas_starts_it_again_once_not_every_frame() {
    let mut f = own_fonts();
    let text = "ABCDEFGHIJKLMNOPQRSTUVWXYZ";
    let frame = |f: &mut Fonts| {
        f.begin_frame();
        let hello = f.layout("Hello", FontId::DEFAULT, 14.0, None);
        let big = f.layout(text, FontId::DEFAULT, 1500.0, None);
        (hello, big)
    };
    frame(&mut f);
    // Started again as the next frame began, the atlas still can't hold it all: what it holds is
    // drawn, the rest is drawn as nothing, and the atlas is left as it is until it's tried again
    // (`RETRY_FIRST` frames on)
    let (hello, big) = frame(&mut f);
    assert_eq!(f.atlas.resets(), 1);
    assert!(!f.atlas_full(), "no other frame is needed");
    assert_eq!(hello.glyphs.len(), 5, "drawn again, into the fresh atlas");
    let both: Vec<PlacedGlyph> = hello.glyphs.iter().chain(&big.glyphs).copied().collect();
    assert_eq!(shared_texels(&both), None);
    let size = f.atlas.size();
    assert!(both.iter().all(|g| g.atlas[2] <= size && g.atlas[3] <= size));
    let (rasterized, kept) = (f.glyphs.len(), f.layouts.recent.len());
    for _ in 0..3 {
        let again = frame(&mut f);
        assert_eq!(again, (hello.clone(), big.clone()));
    }
    assert_eq!(f.atlas.resets(), 1, "never started again");
    assert_eq!((f.glyphs.len(), f.layouts.recent.len()), (rasterized, kept), "nothing drawn or laid out again");
    // Something new that needs room starts it again, at the next frame
    while f.atlas.allocate(2, 2).is_some() {}
    f.layout("abc", FontId::DEFAULT, 14.0, None);
    assert!(f.atlas_full());
    frame(&mut f);
    assert_eq!(f.atlas.resets(), 2);
}

#[test]
fn marks_typed_one_by_one_on_a_letter_are_one_fallback_entry() {
    let mut f = own_fonts();
    let mut text = String::from("a");
    for _ in 0..300 {
        text.push('\u{0301}');
        f.layout(&text, FontId::DEFAULT, 14.0, None);
    }
    assert_eq!(f.fallback.len(), 1, "the letter and its one mark");
    assert!(f.fallback.recent_bytes < 1024, "{}", f.fallback.recent_bytes);
}

#[test]
fn the_fallback_cache_keeps_no_more_than_its_budget() {
    let mut f = own_fonts();
    f.fallback.budget = 16 << 10;
    // A cluster each, of a letter and its own set of marks
    let marks: Vec<char> = (0x0300..0x0370).filter_map(char::from_u32).collect();
    for k in 0..marks.len() {
        for j in k..marks.len() {
            let text: String = std::iter::once('a').chain(marks[k..=j].iter().copied()).collect();
            f.layout(&text, FontId::DEFAULT, 14.0, None);
        }
    }
    assert!(f.fallback.recent_bytes <= f.fallback.budget, "{}", f.fallback.recent_bytes);
    let held: usize = f.fallback.recent.keys().chain(f.fallback.older.keys()).map(FallbackKey::bytes).sum();
    assert!(held <= 2 * f.fallback.budget, "{held}");
}

#[cfg(feature = "system-fonts")]
#[test]
fn a_character_no_system_font_has_is_looked_for_once() {
    let mut f = fonts_with_system(MemoryFontFiles::new());
    // A private use character no font has, under a new set of marks each time
    let mut text = String::from("\u{E000}");
    for mark in 0x0300..0x0320 {
        text.push(char::from_u32(mark).unwrap());
        f.layout(&text, FontId::DEFAULT, 14.0, None);
    }
    assert_eq!(f.system.as_ref().unwrap().searches, 1);
}

/// Fonts whose system fonts are those `files` has in `/fonts` (none: no face has anything),
/// held in memory.
#[cfg(feature = "system-fonts")]
fn fonts_with_system(files: MemoryFontFiles) -> Fonts {
    let mut f = Fonts::new();
    f.set_system_font_source(SystemFontSource::new(files, vec!["/fonts".into()], ""));
    f.set_system_fonts(true);
    f
}

/// `n` private use characters no font has, each its own, in one paragraph.
#[cfg(feature = "system-fonts")]
fn unknown_characters(n: u32) -> String {
    (0..n).map(|i| char::from_u32(0xF0000 + i).unwrap()).collect()
}

#[cfg(feature = "system-fonts")]
#[test]
fn more_unknown_characters_than_the_caches_hold_are_each_searched_for_once() {
    let mut f = fonts_with_system(MemoryFontFiles::new());
    f.system_searches_per_frame = usize::MAX;
    let text = unknown_characters(30_000);
    // Laid out again each frame (a new width each time), as a layout too large to keep was
    for frame in 0..3 {
        f.begin_frame();
        f.layout(&text, FontId::DEFAULT, 14.0, Some(800.0 + frame as f32));
        assert_eq!(f.system.as_ref().unwrap().searches, 30_000, "frame {frame}");
    }
}

#[cfg(feature = "system-fonts")]
#[test]
fn a_frame_searches_the_system_fonts_for_no_more_than_its_share_of_characters() {
    let mut f = fonts_with_system(MemoryFontFiles::new());
    assert_eq!(f.system_searches_per_frame, SYSTEM_SEARCHES_PER_FRAME);
    let share = 300;
    f.system_searches_per_frame = share;
    let text = unknown_characters(1000);
    let mut per_frame = Vec::new();
    let mut searched = 0;
    for _ in 0..6 {
        f.begin_frame();
        f.layout(&text, FontId::DEFAULT, 14.0, Some(800.0));
        let now = f.system.as_ref().unwrap().searches;
        per_frame.push((now - searched, f.needs_another_frame()));
        searched = now;
    }
    assert_eq!(per_frame, vec![(share, true), (share, true), (share, true), (1000 - 3 * share, false), (0, false), (0, false)]);
    // Laid out first, then once more when every character had been looked for, then kept
    assert_eq!(f.laid_out, 2);
}

#[cfg(feature = "system-fonts")]
#[test]
fn text_waiting_on_many_searches_is_laid_out_twice_however_many_frames_they_take() {
    let mut f = fonts_with_system(MemoryFontFiles::new());
    f.system_searches_per_frame = 10;
    // Each character three times, with spaces: each is searched for once all the same
    let text: String = (0..3).flat_map(|_| (0..500u32).map(|i| format!("{} ", char::from_u32(0xF0000 + i).unwrap()))).collect();
    let mut frames = 0;
    loop {
        f.begin_frame();
        f.layout(&text, FontId::DEFAULT, 14.0, Some(300.0));
        frames += 1;
        assert!(f.system.as_ref().unwrap().searches <= 10 * frames, "no more than a frame's share");
        if !f.needs_another_frame() {
            break;
        }
        assert_eq!(f.layouts.pending.len(), 1, "kept as drawn while it waits");
    }
    assert_eq!((frames, f.system.as_ref().unwrap().searches), (50, 500));
    assert_eq!(f.laid_out, 2, "not again for each frame's searches");
    assert!(f.layouts.pending.is_empty());
    f.begin_frame();
    f.layout(&text, FontId::DEFAULT, 14.0, Some(300.0));
    assert_eq!(f.laid_out, 2, "kept once complete");
}

#[cfg(feature = "system-fonts")]
#[test]
fn text_waiting_on_searches_is_kept_only_while_its_drawn() {
    let mut f = fonts_with_system(MemoryFontFiles::new());
    f.system_searches_per_frame = 2;
    let text = unknown_characters(3).repeat(100);
    f.begin_frame();
    f.layout(&text, FontId::DEFAULT, 14.0, None);
    assert_eq!(f.layouts.pending.values().map(|p| p.chars.len()).collect::<Vec<_>>(), vec![1], "the one left, once");
    // A frame that doesn't draw it lets it go
    f.begin_frame();
    f.begin_frame();
    assert!(f.layouts.pending.is_empty());
    // As does a change to the fonts
    f.layout(&unknown_characters(5), FontId::DEFAULT, 14.0, None);
    assert_eq!(f.layouts.pending.len(), 1);
    f.add_font(CJK).unwrap();
    assert!(f.layouts.pending.is_empty());
}

#[test]
fn a_layout_too_large_to_cache_is_kept_while_its_drawn_every_frame() {
    let mut f = own_fonts();
    let text = "abc def ".repeat(5000);
    let big = f.layout(&text, FontId::DEFAULT, 14.0, None);
    let key = Asked::new(&[(&text, SpanStyle::new(FontId::DEFAULT, 14.0))], None).key();
    assert!(layout_bytes(&key, &big) > LAYOUT_CACHE_ONE, "larger than a generation keeps");
    for _ in 0..3 {
        f.begin_frame();
        assert_eq!(f.layout(&text, FontId::DEFAULT, 14.0, None), big);
        f.layout("small", FontId::DEFAULT, 14.0, None);
    }
    assert_eq!(f.laid_out, 2, "the large one and the small one, once each");
    // A frame that doesn't draw it lets it go
    f.begin_frame();
    f.begin_frame();
    f.layout(&text, FontId::DEFAULT, 14.0, None);
    assert_eq!(f.laid_out, 3);
    // No more than a few are kept, the one used longest ago making room, unless this frame drew
    // them all
    f.begin_frame();
    for i in 0..LAYOUT_CACHE_LARGE + 1 {
        f.layout(&format!("{i}{text}"), FontId::DEFAULT, 14.0, None);
    }
    assert_eq!(f.layouts.large.len(), LAYOUT_CACHE_LARGE + 1);
    assert!(!f.layouts.large.iter().any(|(k, _, _)| k.text == text), "the oldest, not drawn this frame, went");
}

#[test]
fn a_frame_drawing_more_large_layouts_than_are_kept_lays_each_out_once() {
    let mut f = own_fonts();
    f.layouts.one = 8 << 10;
    let texts: Vec<String> = (0..LAYOUT_CACHE_LARGE + 2).map(|i| format!("{i} {}", "word ".repeat(400))).collect();
    for _ in 0..3 {
        f.begin_frame();
        for t in &texts {
            f.layout(t, FontId::DEFAULT, 14.0, None);
        }
    }
    assert_eq!(f.laid_out, texts.len(), "each once, not every frame");
    assert_eq!(f.layouts.large.len(), texts.len());
    // Once frames draw fewer, only those are kept
    f.begin_frame();
    f.layout(&texts[0], FontId::DEFAULT, 14.0, None);
    f.begin_frame();
    assert_eq!(f.layouts.large.len(), 1);
    assert_eq!(f.laid_out, texts.len());
}

#[test]
fn glyphs_that_take_no_room_are_kept_no_more_than_the_limit() {
    let mut f = own_fonts();
    f.glyph_limit = 64;
    // Spaces take no room in the atlas, at a new size each frame (an animation)
    let mut most = 0;
    for frame in 0..200 {
        f.begin_frame();
        f.layout("  ", FontId::DEFAULT, 10.0 + frame as f32 * 0.1, None);
        most = most.max(f.glyphs.len());
    }
    assert!(most <= 64, "{most}");
    assert!(f.atlas.resets() > 0, "started again as a full atlas does");
}

#[test]
fn a_frame_drawing_more_glyphs_than_the_limit_starts_again_once() {
    let mut f = own_fonts();
    f.glyph_limit = 10;
    let text = "abcdefghijklmnopqrstuvwxyz";
    for _ in 0..4 {
        f.begin_frame();
        f.layout(text, FontId::DEFAULT, 14.0, None);
    }
    assert_eq!(f.atlas.resets(), 1, "kept past the limit, as the frame draws them");
    assert!(!f.needs_another_frame());
    let all = f.layout(text, FontId::DEFAULT, 14.0, None);
    assert_eq!(all.glyphs.len(), 26);
}

#[test]
fn the_generation_changes_when_what_a_family_name_finds_may() {
    let mut f = own_fonts();
    let mut last = f.generation();
    let mut changed = |f: &Fonts| {
        let now = f.generation();
        std::mem::replace(&mut last, now) != now
    };
    assert_eq!(f.load_family(&["Noto Sans CJK JP"]), None);
    assert!(!changed(&f), "nothing found");
    let cjk = f.add_font(CJK).unwrap();
    assert!(changed(&f));
    assert_eq!(f.load_family(&["Noto Sans CJK JP"]), Some(cjk));
    assert!(!changed(&f), "found among the loaded");
    f.add_face(include_bytes!("../tests/fonts/NotoSans-Bold-test.ttf")).unwrap();
    assert!(changed(&f));
    f.set_system_fonts(true);
    assert!(changed(&f));
}

#[cfg(feature = "system-fonts")]
#[test]
fn loading_a_family_from_the_system_changes_the_generation() {
    let files = MemoryFontFiles::new();
    files.add("/fonts/NotoSansCJK-test.otf", CJK);
    let mut f = fonts_with_system(files);
    let before = f.generation();
    let id = f.load_family(&["Noto Sans CJK JP"]);
    assert!(id.is_some());
    assert_ne!(f.generation(), before);
    let after = f.generation();
    assert_eq!(f.load_family(&["Noto Sans CJK JP"]), id);
    assert_eq!(f.generation(), after, "found again among the loaded");
}

#[test]
fn the_layout_generation_changes_only_when_a_layout_given_out_may_no_longer_hold() {
    let mut f = own_fonts();
    f.layout("kept", FontId::DEFAULT, 14.0, None);
    let g = f.layout_generation();
    f.begin_frame();
    f.layout("kept", FontId::DEFAULT, 14.0, None);
    f.begin_frame();
    assert_eq!(f.layout_generation(), g, "frames laying out the same keep it");
    f.set_pixels_per_point(2.0);
    assert_ne!(f.layout_generation(), g, "a new scale lays text out again");
    let g = f.layout_generation();
    f.add_font(CJK).unwrap();
    assert_ne!(f.layout_generation(), g, "so does a new font");
    // A layout that wasn't kept (glyphs left out for want of room): changed next frame
    let g = f.layout_generation();
    f.gave_unkept = true;
    f.begin_frame();
    assert_ne!(f.layout_generation(), g);
}

#[test]
fn a_long_joined_cluster_keeps_each_character_once_without_comparing_every_pair() {
    // A character that counts how often it's compared with another
    thread_local!(static COMPARED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });
    #[derive(Clone, Copy, Debug)]
    struct Counted(char);
    impl std::hash::Hash for Counted {
        fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
            self.0.hash(state);
        }
    }
    impl PartialEq for Counted {
        fn eq(&self, other: &Self) -> bool {
            COMPARED.with(|n| n.set(n.get() + 1));
            self.0 == other.0
        }
    }
    impl Eq for Counted {}
    // "a" ZWJ X1 ZWJ X2 ... is one cluster, as long as the text, every Xi different
    let distinct: Vec<char> = (0x4E00..0x4E00 + 20_000).filter_map(char::from_u32).collect();
    let text: String = std::iter::once('a').chain(distinct.iter().flat_map(|&c| ['\u{200D}', c])).collect();
    let chars: Vec<char> = text.chars().collect();
    assert!(cluster_starts(&chars).iter().all(|&s| s == 0), "one cluster");
    let needed = each_once(chars.iter().copied().filter(|&c| c != '\u{200D}').chain(distinct.iter().copied()).map(Counted));
    assert_eq!(needed.len(), distinct.len() + 1, "each once");
    assert_eq!(needed[0].0, 'a', "in the order first seen");
    assert!(needed[1..].iter().map(|c| c.0).eq(distinct.iter().copied()));
    // Repeats find their first in a set: comparisons grow with the characters, not their square
    let compared = COMPARED.with(|n| n.get());
    assert!(compared < 4 * chars.len(), "{compared} comparisons for {} characters", chars.len());
    // And the cluster is laid out, from the font that has all of it
    let mut f = own_fonts();
    f.add_font(CJK).unwrap();
    let g = f.layout(&text, FontId::DEFAULT, 14.0, None);
    assert_eq!(g.rows[0].x.len(), chars.len() + 1);
}

#[test]
fn no_two_fonts_give_the_same_generations() {
    // Each changed as often: a widget keeping something of one never takes the other for it
    let (mut a, mut b) = (Fonts::new(), Fonts::new());
    let mut seen = std::collections::HashSet::new();
    for f in [&mut a, &mut b] {
        assert!(seen.insert(("generation", f.generation())) && seen.insert(("layout", f.layout_generation())));
        f.set_system_fonts(false);
        f.set_pixels_per_point(2.0);
        assert!(seen.insert(("generation", f.generation())) && seen.insert(("layout", f.layout_generation())));
    }
}

#[test]
fn a_kept_layout_is_shared_not_copied_or_built_again_to_find_it() {
    let mut f = own_fonts();
    let small = f.layout_shared("shared", FontId::DEFAULT, 14.0, None);
    let text = "a line of a long text\n".repeat(3000);
    let long = f.layout_shared(&text, FontId::DEFAULT, 14.0, Some(300.0));
    assert!(small.is_current(&f) && long.is_current(&f), "both kept");
    let keys = f.keys_made;
    for _ in 0..3 {
        f.begin_frame();
        assert!(Arc::ptr_eq(&f.layout_shared("shared", FontId::DEFAULT, 14.0, None).galley, &small.galley), "the one kept, not a copy");
        assert!(Arc::ptr_eq(&f.layout_shared(&text, FontId::DEFAULT, 14.0, Some(300.0)).galley, &long.galley));
    }
    assert_eq!(f.keys_made, keys, "finding them copies no text");
    // A copy is still given where one is asked for, and the same text in other spans or wrapped
    // otherwise isn't taken for it
    assert_eq!(f.layout("shared", FontId::DEFAULT, 14.0, None), *small.galley);
    let split = f.layout_spans_shared(&[("sha", SpanStyle::new(FontId::DEFAULT, 14.0)), ("red", SpanStyle::new(FontId::DEFAULT, 14.0))], None);
    assert!(!Arc::ptr_eq(&split.galley, &small.galley));
    assert!(!Arc::ptr_eq(&f.layout_shared("shared", FontId::DEFAULT, 14.0, Some(500.0)).galley, &small.galley));
    // A layout given while glyphs were left out isn't kept, and says so
    while f.atlas.allocate(512, 512).is_some() {}
    while f.atlas.allocate(2, 2).is_some() {}
    let left_out = f.layout_shared("Zq", FontId::DEFAULT, 31.0, None);
    assert!(left_out.kept.is_none() && !left_out.is_current(&f));
    // Kept ones stay current while other text is put off; the atlas starting again ends them
    f.begin_frame();
    assert!(!small.is_current(&f), "the atlas started again");
}

#[test]
fn a_hash_shared_by_two_texts_never_gives_one_the_others_layout() {
    let mut f = own_fonts();
    let a = f.layout_shared("first", FontId::DEFAULT, 14.0, None);
    // A key made to share the first's hash, holding another text and layout
    let hash = Asked::new(&[("first", SpanStyle::new(FontId::DEFAULT, 14.0))], None).hash;
    let mut other = Asked::new(&[("other", SpanStyle::new(FontId::DEFAULT, 14.0))], None).key();
    other.hash = hash;
    let b = Arc::new(f.layout("other", FontId::DEFAULT, 14.0, None));
    f.layouts.insert(other, b.clone());
    let again = f.layout_shared("first", FontId::DEFAULT, 14.0, None);
    assert_eq!(*again.galley, *a.galley, "laid out again, not the other's");
    assert!(!Arc::ptr_eq(&again.galley, &b));
}

#[test]
fn only_the_glyphs_of_the_rows_in_view_are_gone_through() {
    let mut f = own_fonts();
    let text = (0..2000).map(|i| format!("line {i} of the text")).collect::<Vec<_>>().join("\n");
    let g = f.layout(&text, FontId::DEFAULT, 14.0, None);
    let rich = f.layout_spans(&[("big\n", SpanStyle { underline: true, ..SpanStyle::new(FontId::DEFAULT, 40.0) }), (&text, SpanStyle { underline: true, ..SpanStyle::new(FontId::DEFAULT, 14.0) })], None);
    for g in [&g, &rich] {
        for (top, bottom) in [(0.0, 300.0), (g.size.y * 0.5, g.size.y * 0.5 + 300.0), (g.size.y - 300.0, g.size.y), (-50.0, 10.0)] {
            let some = g.glyphs_between(top, bottom);
            let deco = g.decorations_between(top, bottom);
            assert!(!some.is_empty() && some.len() < 1000, "{} of {}", some.len(), g.glyphs.len());
            assert_eq!(deco.is_empty(), g.decorations.is_empty(), "underlined rows in view");
            assert!(deco.len() < 100, "{}", deco.len());
            // Every glyph and decoration reaching into the view is among them
            let at = |s: &[PlacedGlyph], x: &PlacedGlyph| s.iter().any(|y| std::ptr::eq(x, y));
            for x in g.glyphs.iter().filter(|x| x.rect.max.y > top && x.rect.min.y < bottom) {
                assert!(at(some, x), "{:?} in {top}..{bottom}", x.rect);
            }
            for d in g.decorations.iter().filter(|d| d.rect.max.y > top && d.rect.min.y < bottom) {
                assert!(deco.iter().any(|e| std::ptr::eq(d, e)));
            }
        }
        assert!(g.glyphs_between(g.size.y + 500.0, g.size.y + 900.0).is_empty());
    }
}

#[test]
fn rows_found_by_halving_are_those_found_by_going_through_them_all() {
    let mut f = own_fonts();
    let text = (0..60).map(|i| if i % 7 == 3 { String::new() } else { format!("line {i} wraps somewhere along its words") }).collect::<Vec<_>>().join("\n");
    let g = f.layout_spans(&[("Big\n", SpanStyle::new(FontId::DEFAULT, 30.0)), (&text, SpanStyle::new(FontId::DEFAULT, 14.0))], Some(120.0));
    let n = g.rows.last().map_or(0, |r| r.char_start + r.spans.len());
    for k in 0..400 {
        let p = vec2((k % 13) as f32 * 11.0 - 5.0, k as f32 * g.size.y / 380.0 - 10.0);
        let row = g.rows.iter().rposition(|r| p.y >= r.y).unwrap_or(0);
        let r = &g.rows[row];
        let best = (0..r.x.len()).fold(0, |b, i| if (r.x[i] - p.x).abs() < (r.x[b] - p.x).abs() { i } else { b });
        assert_eq!(g.char_at(p), r.char_start + best, "{p:?}");
        let under = g.rows.iter().find(|r| p.y >= r.y && p.y < r.y + r.height).and_then(|r| r.spans.iter().position(|s| p.x >= s[0] && p.x < s[1]).map(|i| r.char_start + i));
        assert_eq!(g.char_under(p), under, "{p:?}");
    }
    for (a, b) in [(0, n), (0, 0), (3, 4), (40, 200), (n / 2, n / 2 + 1), (n - 5, n + 9), (n + 1, n + 3)] {
        let all: Vec<Rect> = g
            .rows
            .iter()
            .flat_map(|row| {
                let (x, y) = (a.max(row.char_start), b.min(row.char_start + row.spans.len()));
                if x < y { g.selection_rects(x, y) } else { Vec::new() }
            })
            .collect();
        assert_eq!(g.selection_rects(a, b), all, "{a}..{b}");
    }
}

#[test]
fn a_mark_a_font_puts_far_from_its_row_is_drawn_where_it_is() {
    let mut f = own_fonts();
    let text = (0..400).map(|i| format!("line {i} of the text")).collect::<Vec<_>>().join("\n");
    let rich = f.layout_spans(&[(&text, SpanStyle { underline: true, ..SpanStyle::new(FontId::DEFAULT, 14.0) })], None);
    let lh = rich.rows[0].height;
    let ends: Vec<[usize; 2]> = rich.ink.iter().map(|k| [k.glyph_end, k.decoration_end]).collect();
    assert_eq!(ends.len(), rich.rows.len());
    // A font placing a mark of row 10 and a decoration of row 20 a hundred rows below them,
    // and a mark of row 300 a hundred rows above it
    let mut g = rich.clone();
    let moved = |r: Rect, dy: f32| r.translate(vec2(0.0, dy));
    let (far_down, far_up) = (ends[9][0], ends[299][0]);
    g.glyphs[far_down].rect = moved(g.glyphs[far_down].rect, 100.0 * lh);
    g.glyphs[far_up].rect = moved(g.glyphs[far_up].rect, -100.0 * lh);
    let deco = ends[19][1];
    g.decorations[deco].rect = moved(g.decorations[deco].rect, 100.0 * lh);
    g.index_ink(&ends);
    for (i, top) in [(Some(far_down), g.glyphs[far_down].rect.min.y), (Some(far_up), g.glyphs[far_up].rect.min.y), (None, g.decorations[deco].rect.min.y)] {
        let (top, bottom) = (top - lh, top + lh);
        match i {
            Some(i) => assert!(g.glyphs_between(top, bottom).iter().any(|x| std::ptr::eq(x, &g.glyphs[i])), "the glyph moved to {top} is drawn"),
            None => assert!(g.decorations_between(top, bottom).iter().any(|x| std::ptr::eq(x, &g.decorations[deco])), "the decoration moved to {top} is drawn"),
        }
        // Every glyph and decoration reaching into the view is among them
        let (some, decos) = (g.glyphs_between(top, bottom), g.decorations_between(top, bottom));
        for x in g.glyphs.iter().filter(|x| x.rect.max.y > top && x.rect.min.y < bottom) {
            assert!(some.iter().any(|y| std::ptr::eq(x, y)));
        }
        for d in g.decorations.iter().filter(|d| d.rect.max.y > top && d.rect.min.y < bottom) {
            assert!(decos.iter().any(|e| std::ptr::eq(d, e)));
        }
    }
    // Text drawn where fonts usually put it is found by halving: only the rows in view
    let middle = rich.size.y * 0.5;
    assert!(rich.glyphs_between(middle, middle + 3.0 * lh).len() < 100);
}

#[test]
fn glyphs_left_out_for_want_of_room_are_drawn_once_the_screen_needs_less() {
    let mut f = own_fonts();
    let all = "ABCDEFGHIJKLMNOPQRSTUVWXYZ";
    let big = |f: &mut Fonts, text: &str| {
        f.begin_frame();
        f.layout_shared(text, FontId::DEFAULT, 1500.0, None)
    };
    // More than an atlas holds, frame after frame: it starts again now and then to try what was
    // left out, not every frame
    let mut frames = 0;
    for _ in 0..200 {
        big(&mut f, all);
        frames += 1;
    }
    let resets = f.atlas.resets();
    assert!((2..=6).contains(&resets), "{resets} in {frames} frames");
    let shown = |g: &Galley| g.glyphs.iter().filter(|g| g.atlas[2] > g.atlas[0]).count();
    let first = big(&mut f, all);
    assert!(shown(&first) < 26, "some drawn as nothing");
    // The screen needs less: the letters left out are drawn within a bounded number of frames
    let missing: String = all.chars().filter(|&c| shown(&f.layout_shared(&c.to_string(), FontId::DEFAULT, 1500.0, None)) == 0).take(3).collect();
    assert_eq!(missing.chars().count(), 3, "letters left out");
    let mut waited = 0;
    while shown(&big(&mut f, &missing)) < 3 {
        waited += 1;
        assert!(waited <= RETRY_MOST + 1, "still left out after {waited} frames");
    }
    // And once they fit, the atlas is left alone
    let resets = f.atlas.resets();
    for _ in 0..(2 * RETRY_MOST) {
        assert_eq!(shown(&big(&mut f, &missing)), 3);
    }
    assert_eq!(f.atlas.resets(), resets);
}

#[test]
fn a_galley_the_app_cut_short_added_to_or_moved_is_drawn_as_it_now_is() {
    let mut f = own_fonts();
    let text = (0..200).map(|i| format!("line {i} of the text")).collect::<Vec<_>>().join("\n");
    let underlined = SpanStyle { underline: true, ..SpanStyle::new(FontId::DEFAULT, 14.0) };
    let laid = f.layout_spans(&[(&text, underlined)], None);
    let (top, bottom) = (laid.size.y * 0.5, laid.size.y * 0.5 + 100.0);
    let reaching = |g: &Galley| -> (Vec<PlacedGlyph>, Vec<Decoration>) {
        (g.glyphs.iter().filter(|x| x.rect.max.y > top && x.rect.min.y < bottom).copied().collect(), g.decorations.iter().filter(|d| d.rect.max.y > top && d.rect.min.y < bottom).copied().collect())
    };
    let found_all = |g: &Galley, what: &str| {
        let (some, decos) = (g.glyphs_between(top, bottom), g.decorations_between(top, bottom));
        let (want, want_decos) = reaching(g);
        assert!(!want.is_empty() && !want_decos.is_empty(), "{what}: something in view");
        assert!(want.iter().all(|x| some.contains(x)), "{what}: every glyph in view found");
        assert!(want_decos.iter().all(|d| decos.contains(d)), "{what}: every decoration in view found");
    };
    found_all(&laid, "as laid out");
    // Cut short (letters written so far): no slice past its end
    for keep in [3, laid.glyphs.len() / 2 + 7, laid.glyphs.len() - 1] {
        let mut g = laid.clone();
        g.glyphs.truncate(keep);
        g.decorations.truncate(keep.min(g.decorations.len() - 1));
        let (some, decos) = (g.glyphs_between(top, bottom), g.decorations_between(top, bottom));
        let (want, want_decos) = reaching(&g);
        assert!(want.iter().all(|x| some.contains(x)) && want_decos.iter().all(|d| decos.contains(d)), "cut to {keep}");
        assert!(g.glyphs_between(-10.0, 5.0).len() <= g.glyphs.len());
    }
    let mut g = laid.clone();
    g.glyphs.clear();
    g.decorations.clear();
    assert!(g.glyphs_between(top, bottom).is_empty() && g.decorations_between(top, bottom).is_empty());
    // Filtered, or added to: a glyph put in view is drawn
    let mut g = laid.clone();
    g.glyphs.retain(|x| x.rect.min.y > top);
    g.decorations.retain(|d| d.rect.min.y > top);
    found_all(&g, "filtered");
    let mut g = laid.clone();
    let mut extra = g.glyphs[0];
    extra.rect = extra.rect.translate(vec2(0.0, top + 10.0));
    g.glyphs.push(extra);
    assert!(g.glyphs_between(top, bottom).contains(&extra), "the glyph added in view");
    // Moved, every glyph and decoration: those moved into view are drawn, none culled by where
    // they were
    let mut g = laid.clone();
    for x in &mut g.glyphs {
        x.rect = x.rect.translate(vec2(0.0, -laid.size.y * 0.4));
    }
    for d in &mut g.decorations {
        d.rect = d.rect.translate(vec2(0.0, -laid.size.y * 0.4));
    }
    found_all(&g, "moved up");
}

#[test]
fn glyphs_left_out_are_tried_again_in_time_however_few_frames_are_drawn() {
    let mut f = own_fonts();
    let all: String = ('!'..='~').collect();
    let few: String = all.chars().skip(74).collect();
    let shown = |g: &Galley| g.glyphs.iter().filter(|g| g.atlas[2] > g.atlas[0]).count();
    let frame = |f: &mut Fonts, t: f64, text: &str| {
        f.begin_frame_at(t);
        f.layout_shared(text, FontId::DEFAULT, 700.0, None)
    };
    // More than the atlas holds: it starts again as the next frame begins, and some are still
    // left out, with no other frame needed at once
    frame(&mut f, 0.0, &all);
    assert_eq!(f.retry_due(), None, "nothing left out of a fresh atlas yet");
    let g = frame(&mut f, 0.02, &all);
    assert!(shown(&g) < all.chars().count(), "some drawn as nothing");
    assert!(!f.needs_another_frame());
    let due = f.retry_due().expect("a frame is wanted later");
    assert!(due > 0.02 && due < 1.0, "{due}");
    // An app drawing only when something happens: two frames of the same before then, and one at
    // that time, showing less
    for t in [0.03, due - 0.01] {
        frame(&mut f, t, &all);
        assert_eq!(f.retry_due(), Some(due), "still waiting at {t}");
    }
    let resets = f.atlas.resets();
    let g = frame(&mut f, due, &few);
    assert_eq!(f.atlas.resets(), resets + 1, "tried again");
    assert_eq!(shown(&g), few.chars().count(), "every letter drawn");
    assert_eq!(f.retry_due(), None, "nothing waits");
    // A screen that keeps needing more than the atlas holds is drawn again now and then, each
    // wait longer than the one before: never a frame after frame
    let (mut t, mut waits) = (100.0, Vec::new());
    frame(&mut f, t, &all);
    for _ in 0..6 {
        t += 0.01;
        frame(&mut f, t, &all);
        let at = f.retry_due().expect("tried again later");
        waits.push(at - t);
        t = at;
    }
    assert!(waits.windows(2).all(|w| w[1] > w[0]), "{waits:?}");
}

#[test]
fn an_underline_found_on_a_layout_is_the_one_laying_it_out_underlined_draws() {
    let mut f = own_fonts();
    let plain = SpanStyle::new(FontId::DEFAULT, 14.0);
    let link = SpanStyle { size: 16.0, ..plain };
    for (before, linked, after, wrap) in [
        ("See ", "the docs", " now.", None),
        ("A long line of text before ", "a link that wraps over several rows of its own ", "and after it.", Some(120.0)),
        ("Marks: ", "e\u{301}te\u{301} cafe\u{301}", "!", None),
        ("Mixed ", "שלום עולם and more", " end", Some(90.0)),
    ] {
        let spans = |l: SpanStyle| [(before, plain), (linked, l), (after, plain)];
        let bare = f.layout_spans(&spans(link), wrap);
        let lined = f.layout_spans(&spans(SpanStyle { underline: true, ..link }), wrap);
        assert_eq!(bare.glyphs, lined.glyphs, "underlining moves nothing");
        let text: Vec<char> = [before, linked, after].concat().chars().collect();
        let start = before.chars().count();
        let found = bare.underline_rects(start, start + linked.chars().count(), link.size, |i| text.get(i).copied());
        let want: Vec<Rect> = lined.decorations.iter().filter(|d| d.kind == DecorationKind::Underline).map(|d| d.rect).collect();
        assert!(!want.is_empty());
        assert_eq!(found, want, "{linked:?}");
    }
}

#[test]
fn an_underline_on_a_row_ending_in_many_spaces_reads_none_of_the_text() {
    let mut f = own_fonts();
    let plain = SpanStyle::new(FontId::DEFAULT, 14.0);
    let spaces = " ".repeat(20_000);
    for wrap in [None, Some(200.0)] {
        let g = f.layout_spans(&[("Intro. ", plain), ("the link", plain), (&spaces, plain), ("\nmore", plain)], wrap);
        let text: Vec<char> = ["Intro. ", "the link", &spaces, "\nmore"].concat().chars().collect();
        let read = std::cell::Cell::new(0);
        let found = g.underline_rects(7, 15, 14.0, |i| {
            read.set(read.get() + 1);
            text.get(i).copied()
        });
        assert_eq!(found.len(), 1, "one piece under the link");
        assert_eq!(read.get(), 0, "where the row's spaces start was noted as it was laid out");
        // A row the app has changed is told by its text, as before
        let mut changed = g.clone();
        changed.rows[0].char_start += 1;
        let read = std::cell::Cell::new(0);
        changed.underline_rects(7, 15, 14.0, |i| {
            read.set(read.get() + 1);
            text.get(i).copied()
        });
        assert!(read.get() > 0);
    }
}

#[test]
fn glyphs_left_out_wait_as_long_whatever_the_time_and_at_once_when_the_clock_goes_back() {
    let all: String = ('!'..='~').collect();
    let frame = |f: &mut Fonts, t: f64| {
        f.begin_frame_at(t);
        f.layout_shared(&all, FontId::DEFAULT, 700.0, None);
    };
    // Forty frames at one time, as an app drawing only when something happens gives them: the
    // atlas starts again as often, and the waits are as long, at a time too large to add a
    // wait to without rounding
    let run = |t: f64| {
        let mut f = own_fonts();
        let (r0, mut waits) = (f.atlas.resets(), Vec::new());
        for _ in 0..40 {
            frame(&mut f, t);
            waits.extend(f.retry_wait());
        }
        (f.atlas.resets() - r0, waits)
    };
    let (resets, waits) = run(1.0);
    assert!(resets <= 3 && !waits.is_empty(), "{resets} {waits:?}");
    assert!(waits.iter().all(|&w| w > 0.2), "{waits:?}");
    let (big_resets, big_waits) = run(1e17);
    assert_eq!(big_resets, resets, "the atlas started again as often at a large time");
    assert_eq!(big_waits, waits, "waiting as long");
    // A clock gone back: tried again at once, not when it's back where it was
    let mut f = own_fonts();
    frame(&mut f, 1000.0);
    frame(&mut f, 1000.02);
    assert!(f.retry_wait().is_some_and(|w| w > 0.0), "left out, waiting");
    let resets = f.atlas.resets();
    frame(&mut f, 5.0);
    assert_eq!(f.atlas.resets(), resets + 1, "tried again");
    let wait = f.retry_wait().expect("still more than the atlas holds");
    assert!(wait < 20.0, "the next wait counts from now: {wait}");
    assert!(f.retry_due().is_some_and(|at| at < 30.0));
}

/// Carets of row `r` of `g`, left to right as the characters come (each at least the last).
fn carets_rise(g: &Galley, r: usize) -> bool {
    g.rows[r].x.windows(2).all(|w| w[1] >= w[0] - 0.01)
}

#[test]
fn a_row_of_only_spaces_is_laid_out_from_its_left() {
    let mut f = own_fonts();
    // Typed into an empty field: the caret moves right from 0, never left of it
    let g = f.layout("   ", FontId::DEFAULT, 16.0, None);
    let x: Vec<f32> = (0..=3).map(|i| g.caret_pos(i).x).collect();
    assert!(x[0].abs() < 0.01 && x.windows(2).all(|w| w[1] > w[0]), "{x:?}");
    assert_eq!(g.char_at(vec2(x[1] + 0.5, 5.0)), 1);
    assert!(g.selection_rects(0, 3).iter().all(|r| r.min.x >= -0.01));
    // Spaces wrapped onto a row of their own before a long word
    let g = f.layout("    abcdefghij", FontId::DEFAULT, 16.0, Some(30.0));
    assert!(g.rows.len() > 1 && g.rows[0].x.iter().all(|&x| x >= -0.01) && carets_rise(&g, 0), "{:?}", g.rows[0].x);
}

#[cfg(feature = "bidi")]
#[test]
fn a_right_to_left_row_of_only_spaces_is_laid_out_from_its_left() {
    let mut f = own_fonts();
    f.add_font(ARABIC).unwrap();
    let g = f.layout("   سلامسلام", FontId::DEFAULT, 16.0, Some(30.0));
    let row = &g.rows[0];
    assert_eq!(row.spans.len(), 3, "the spaces wrap onto a row of their own");
    // Right to left from the first space, all of them right of 0
    assert!(row.x.iter().all(|&x| x >= -0.01) && row.x.windows(2).all(|w| w[1] < w[0]), "{:?}", row.x);
    assert!(row.x[3].abs() < 0.01);
}

#[cfg(feature = "bidi")]
#[test]
fn a_space_first_in_a_right_to_left_line_is_within_its_width() {
    let mut f = own_fonts();
    f.add_font(ARABIC).unwrap();
    let style = SpanStyle { underline: true, ..SpanStyle::new(FontId::DEFAULT, 16.0) };
    for text in ["  سلام", "\u{3000}سلام", "\tسلام"] {
        let g = f.layout_spans(&[(text, style)], None);
        // At the line's right end, underlined: the line is as wide as all of it
        let right = g.rows[0].spans.iter().map(|s| s[1]).fold(0.0, f32::max);
        assert!((g.size.x - right).abs() < 0.01, "{text:?}: {} vs {right}", g.size.x);
        assert!(drawn_inside(&g, text), "{text:?}");
        assert!(g.rows[0].x.iter().all(|&x| x <= g.size.x + 0.01));
    }
}

#[cfg(feature = "bidi")]
#[test]
fn spaces_before_a_closing_isolate_or_embedding_hang_as_without_it() {
    let mut f = own_fonts();
    f.add_font(ARABIC).unwrap();
    let style = SpanStyle { underline: true, ..SpanStyle::new(FontId::DEFAULT, 16.0) };
    let bare = f.layout_spans(&[("سلام \u{2066}abc", style)], None);
    for text in ["سلام \u{2066}abc  \u{2069}", "سلام \u{202A}abc  \u{202C}"] {
        let g = f.layout_spans(&[(text, style)], None);
        // The spaces hang off the left as at a line's end without the control, not before the text
        assert!((g.size.x - bare.size.x).abs() < 0.01, "{text:?}: {} vs {}", g.size.x, bare.size.x);
        let spans = &g.rows[0].spans;
        assert!(spans[9][1] <= 0.01 && spans[10][1] <= 0.01, "{text:?}: {spans:?}");
        let text_left = spans[..9].iter().filter(|s| s[1] > s[0]).map(|s| s[0]).fold(f32::MAX, f32::min);
        assert!(text_left.abs() < 0.01, "{text:?}: the text starts at 0, not {text_left}");
        assert!(drawn_inside(&g, text), "{text:?}");
        let chars: Vec<char> = text.chars().collect();
        assert_eq!(g.underline_rects(0, chars.len(), 16.0, |i| chars.get(i).copied()), bare.underline_rects(0, 9, 16.0, |i| chars.get(i).copied()));
    }
}

#[test]
fn a_hidden_control_after_a_letter_takes_none_of_its_width() {
    let mut f = own_fonts();
    let plain = f.layout("abcd", FontId::DEFAULT, 16.0, None);
    let b = plain.selection_rects(1, 2)[0].width();
    for control in ['\u{200E}', '\u{200F}', '\u{200B}', '\u{202C}', '\u{2069}'] {
        let text = format!("ab{control}cd");
        let g = f.layout(&text, FontId::DEFAULT, 16.0, None);
        let row = &g.rows[0];
        assert!((row.spans[1][1] - row.spans[1][0] - b).abs() < 0.01, "{control:?}: b keeps its width: {:?}", row.spans);
        assert!(row.spans[2][1] - row.spans[2][0] < 0.01, "{control:?}: the control takes none: {:?}", row.spans);
        assert!((g.selection_rects(1, 2)[0].width() - b).abs() < 0.01);
        assert!(carets_rise(&g, 0));
    }
}

#[test]
fn a_hidden_control_in_a_ligature_or_a_cluster_takes_none_of_its_width() {
    let mut f = own_fonts();
    // f and i make one glyph across the control, shared by the two of them
    for text in ["af\u{202A}i", "af\u{2060}i", "af\u{00AD}i"] {
        let g = f.layout(text, FontId::DEFAULT, 16.0, None);
        let s = &g.rows[0].spans;
        assert!(s[2][1] - s[2][0] < 0.01, "{text:?}: {s:?}");
        assert!(s[1][1] > s[1][0] + 0.5 && s[3][1] > s[3][0] + 0.5, "{text:?}: {s:?}");
        assert!((s[1][1] - s[1][0] - (s[3][1] - s[3][0])).abs() < 0.01, "{text:?}: halves: {s:?}");
    }
    // A selector and a joiner in a cluster: the character they're with keeps all its width
    let g = f.layout("d\u{200D}e", FontId::DEFAULT, 16.0, None);
    let s = &g.rows[0].spans;
    assert!(s[1][1] - s[1][0] < 0.01, "{s:?}");
}

#[cfg(feature = "bidi")]
#[test]
fn a_hidden_control_first_in_a_right_to_left_row_sits_where_the_text_starts() {
    let mut f = own_fonts();
    f.add_font(ARABIC).unwrap();
    // A mark of direction starting right-to-left text: its caret is at the text's right, not at 0
    for text in ["\u{200F}سلام", "\u{202B}\u{200F}سلام"] {
        let g = f.layout(text, FontId::DEFAULT, 16.0, None);
        let row = &g.rows[0];
        let first = text.chars().count() - 4;
        assert!(row.x[first] > g.size.x - 0.01, "{text:?}: {:?}", row.x);
        assert!(row.x[..first].iter().all(|&x| (x - row.x[first]).abs() < 0.01), "{text:?}: {:?}", row.x);
        assert!(row.spans[..first].iter().all(|s| (s[0] - row.x[first]).abs() < 0.01 && s[1] == s[0]));
    }
}

#[test]
fn wrapping_never_leaves_a_row_of_only_a_hidden_control() {
    let mut f = own_fonts();
    f.add_font(CJK).unwrap();
    let ffi = f.layout("ffi", FontId::DEFAULT, 16.0, None).size.x;
    let ideograph = f.layout("字", FontId::DEFAULT, 16.0, None).size.x;
    // Too narrow for the word, after a space and an isolate; an ideograph after a control; and
    // a space carrying a mark (drawn) after an ideograph after an isolate, whose only break
    // before is after the isolate
    for (text, wrap) in [("b \u{2066}ffi", ffi * 0.8), ("\u{202C}字字", ideograph * 1.5), ("\u{2066}一\u{3000} \u{301}x", ideograph * 1.1)] {
        let g = f.layout(text, FontId::DEFAULT, 16.0, Some(wrap));
        for (k, row) in g.rows.iter().enumerate() {
            assert!(row.spans.iter().any(|s| s[1] > s[0]), "{text:?}: row {k} has nothing drawn: {:?}", g.rows.iter().map(|r| r.char_start).collect::<Vec<_>>());
        }
    }
}

/// Text laid out in the width it was measured at, give or take rounding error, stays on one line.
#[test]
fn text_in_a_room_its_own_width_less_rounding_error_stays_on_one_line() {
    let mut f = own_fonts();
    let text = "2026-12-03 22:50";
    let whole = f.layout(text, FontId::DEFAULT, 14.0, None);
    for less in [0.0, 1e-5, 1e-3] {
        let g = f.layout(text, FontId::DEFAULT, 14.0, Some(whole.size.x - less));
        assert_eq!(g.rows.len(), 1, "{less} short of its width");
    }
    let g = f.layout(text, FontId::DEFAULT, 14.0, Some(whole.size.x - 1.0));
    assert_eq!(g.rows.len(), 2, "a point short wraps");
}

// --- Letter spacing ------------------------------------------------------------------------

#[test]
fn letter_spacing_puts_room_after_every_character_drawn() {
    let mut f = own_fonts();
    let plain = f.layout_spans(&[("LIGHTS", style(20.0))], None);
    let spaced = f.layout_spans(&[("LIGHTS", SpanStyle { letter_spacing: 2.0, ..style(20.0) })], None);
    // Each caret one spacing further on than the one before it was
    let (a, b) = (&plain.rows[0].x, &spaced.rows[0].x);
    for i in 0..a.len() {
        assert!((b[i] - a[i] - 2.0 * i as f32).abs() < 1e-3, "caret {i}: {} and {}", a[i], b[i]);
    }
    assert!((spaced.size.x - plain.size.x - 12.0).abs() < 1e-3);
    // The same text spaced and not are kept apart
    let again = f.layout_spans(&[("LIGHTS", style(20.0))], None);
    assert_eq!(again, plain);
    // Only the span spaced: "ab" then "cd" spaced, which wraps by its own width
    let mixed = f.layout_spans(&[("ab", style(20.0)), ("cd", SpanStyle { letter_spacing: 3.0, ..style(20.0) })], None);
    let unspaced = f.layout_spans(&[("ab", style(20.0)), ("cd", style(20.0))], None);
    let (m, u) = (&mixed.rows[0].x, &unspaced.rows[0].x);
    assert_eq!(&m[..3], &u[..3]);
    assert!((m[4] - u[4] - 6.0).abs() < 1e-3);
}

#[test]
fn a_character_drawn_as_nothing_takes_no_letter_spacing() {
    let mut f = own_fonts();
    let spaced = |f: &mut Fonts, t: &str| f.layout_spans(&[(t, SpanStyle { letter_spacing: 4.0, ..style(14.0) })], None).size.x;
    // A mark of direction and a zero-width space are drawn as nothing: no room for them
    assert!((spaced(&mut f, "a\u{200e}b") - spaced(&mut f, "ab")).abs() < 1e-3);
    assert!((spaced(&mut f, "a\u{200b}b") - spaced(&mut f, "ab")).abs() < 1e-3);
}

// --- The bundled monospaced font -----------------------------------------------------------

#[cfg(feature = "mono")]
#[test]
fn the_bundled_monospaced_font_is_loaded_with_its_own_bold() {
    let mut f = Fonts::new();
    f.set_system_fonts(false);
    assert_eq!(f.families[FontId::MONO.0].name, "Noto Sans Mono");
    // Every character as wide as every other
    let w = f.measure("M", FontId::MONO, 14.0).x;
    for text in ["iiii", "WWWW", "....", "────", "ÆØÅé"] {
        assert!((f.measure(text, FontId::MONO, 14.0).x - w * 4.0).abs() < 1e-3, "{text}");
    }
    // Bold from its own face, not thickened; italic slanted from the upright one (the font has none)
    let bold = f.face_of_style(FontId::MONO, 700, false);
    assert_eq!((f.faces[bold].weight, f.synthetic(bold, 700, false)), (700, 0));
    let italic = f.face_of_style(FontId::MONO, 400, true);
    assert_eq!(f.synthetic(italic, 400, true), SYNTH_ITALIC);
    // Default text is still Noto Sans
    assert_eq!(f.families[FontId::DEFAULT.0].name, "Noto Sans");
}

/// The subset has every character fonts/README.md says it keeps, in both faces.
#[cfg(feature = "mono")]
#[test]
fn the_bundled_monospaced_subset_has_what_its_readme_lists() {
    let ranges = [(0x20, 0x7e), (0xa0, 0x17f), (0x2010, 0x2027), (0x2030, 0x203a), (0x20ac, 0x20ac), (0x2122, 0x2122), (0x2190, 0x2195), (0x2500, 0x25ff), (0xfffd, 0xfffd)];
    for bytes in MONO_FONTS {
        let font = fabric_font::Font::from_bytes(bytes, 0).unwrap();
        for (a, b) in ranges {
            for c in (a..=b).filter_map(char::from_u32) {
                // (The soft hyphen is drawn as nothing)
                if c == '\u{ad}' {
                    continue;
                }
                assert_ne!(font.glyph_index(c), 0, "U+{:04X} in {}", c as u32, font.info().family);
            }
        }
    }
}
