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
    f.add_font(CJK).unwrap();
    let after = f.layout("a漢", FontId::DEFAULT, 16.0, None);
    // Before, Noto Sans's box for what it lacks; after, the ideograph, much wider
    assert!(after.glyphs[1].rect.width() > before.glyphs.get(1).map_or(0.0, |g| g.rect.width()));
    assert_eq!(f.face_count(), 2);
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
    assert_eq!(f.face_for(f.ids[0], &['漢'], false), loaded);
    f.set_system_fonts(false);
    assert_ne!(f.face_for(f.ids[0], &['漢'], false), loaded);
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
fn a_full_atlas_starts_again_and_new_text_is_still_drawn() {
    let mut f = own_fonts();
    f.layout("before", FontId::DEFAULT, 14.0, None);
    let generation = f.atlas.generation();
    // Fill every place in the atlas, at its largest
    while f.atlas.allocate(512, 512).is_some() {}
    let g = f.layout("after", FontId::DEFAULT, 14.0, None);
    assert_eq!(g.glyphs.len(), 5, "every letter drawn");
    assert!(f.atlas.generation() > generation, "the atlas started again");
    assert!(g.glyphs.iter().all(|g| g.atlas[2] > g.atlas[0]));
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
fn text_laid_out_as_the_atlas_starts_again_is_laid_out_again() {
    let mut f = own_fonts();
    // An atlas one glyph from full: the layout fills it partway through
    while f.atlas.allocate(400, 400).is_some() {}
    while f.atlas.allocate(8, 8).is_some() {}
    let g = f.layout("Settings", FontId::DEFAULT, 14.0, None);
    // Every glyph is in the atlas as it is now: no two share a place
    let mut places: Vec<[u32; 4]> = g.glyphs.iter().map(|g| g.atlas).collect();
    let all = places.len();
    places.sort();
    places.dedup();
    assert_eq!(places.len(), all - 1, "only the two t's share theirs: {:?}", g.glyphs);
    // And what's kept is the same
    assert_eq!(f.layout("Settings", FontId::DEFAULT, 14.0, None), g);
}

#[test]
fn clusters_hold_a_letter_and_what_is_drawn_with_it() {
    let chars: Vec<char> = "e\u{0301}👍🏽🇺🇸a".chars().collect();
    assert_eq!(cluster_starts(&chars), vec![0, 0, 2, 2, 4, 4, 6]);
}
