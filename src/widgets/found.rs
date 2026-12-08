//! Text a search found, marked where it shows: `Found` says what to look for (in any case, or
//! only as written) and finds it in a text; `RichText::marked` splits a rich text's spans so each
//! occurrence is a span of its own with `found` set, which `rich_label` draws on the theme's
//! `found` tint (as a browser's find marks what it found), telling where the first is
//! (`RichResponse::found`). `MarkdownStyle::found` marks it through a whole document, and a code
//! editor has its own (`CodeEditor::set_marks`).

use super::rich_text::{RichSpan, RichText};
use std::ops::Range;

/// What a search found, to mark where it shows.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Found {
    /// The text found.
    pub text: String,
    /// Only where it's written in the same case (otherwise in any case).
    pub case_sensitive: bool,
}

impl Found {
    pub fn new(text: impl Into<String>, case_sensitive: bool) -> Found {
        Found { text: text.into(), case_sensitive }
    }

    /// Where it is in `hay`, as byte ranges in order, none overlapping (none for an empty text).
    /// In any case, each character is compared by its lower case (its first character, so a
    /// letter that lowers to two is compared by the first).
    pub fn ranges_in(&self, hay: &str) -> Vec<Range<usize>> {
        if self.text.is_empty() {
            return Vec::new();
        }
        if self.case_sensitive {
            return hay.match_indices(self.text.as_str()).map(|(at, m)| at..at + m.len()).collect();
        }
        let fold = |c: char| c.to_lowercase().next().unwrap_or(c);
        let needle: Vec<char> = self.text.chars().map(fold).collect();
        let chars: Vec<(usize, char)> = hay.char_indices().map(|(i, c)| (i, fold(c))).collect();
        let mut out = Vec::new();
        let mut i = 0;
        while i + needle.len() <= chars.len() {
            if chars[i..i + needle.len()].iter().zip(&needle).all(|((_, a), b)| a == b) {
                let end = chars.get(i + needle.len()).map_or(hay.len(), |(b, _)| *b);
                out.push(chars[i].0..end);
                i += needle.len();
            } else {
                i += 1;
            }
        }
        out
    }

    /// Where it is in `hay`, as `ranges_in` finds it, in characters.
    pub fn char_ranges_in(&self, hay: &str) -> Vec<Range<usize>> {
        let ranges = self.ranges_in(hay);
        if ranges.is_empty() {
            return ranges;
        }
        let char_of = |byte: usize| hay[..byte].chars().count();
        ranges.into_iter().map(|r| char_of(r.start)..char_of(r.end)).collect()
    }
}

impl RichText {
    /// This text with every place `found` is (across spans too: "a **b**" holds "a b") a span of
    /// its own marked `found`, drawn on the theme's found tint; None when it isn't in it.
    pub fn marked(&self, found: &Found) -> Option<RichText> {
        let text: String = self.spans.iter().map(|s| s.text.as_str()).collect();
        let ranges = found.ranges_in(&text);
        if ranges.is_empty() {
            return None;
        }
        // Where spans are cut: each range's ends
        let mut out = self.clone();
        out.spans.clear();
        let mut at = 0;
        for span in &self.spans {
            let (start, end) = (at, at + span.text.len());
            at = end;
            let mut cuts: Vec<usize> = ranges.iter().flat_map(|r| [r.start, r.end]).filter(|&c| c > start && c < end).collect();
            cuts.dedup();
            let mut from = start;
            for (k, to) in cuts.into_iter().chain(std::iter::once(end)).enumerate() {
                if to <= from {
                    continue;
                }
                let inside = ranges.iter().any(|r| r.start <= from && to <= r.end);
                let piece = RichSpan {
                    text: span.text[from - start..to - start].to_string(),
                    found: span.found || inside,
                    // (A link cut in pieces is still one link)
                    link_continued: if k > 0 { span.link.is_some() } else { span.link_continued },
                    ..span.clone()
                };
                out.spans.push(piece);
                from = to;
            }
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn found_text_is_found_in_any_case_or_only_as_written() {
        let any = Found::new("Roll", false);
        assert_eq!(any.ranges_in("roll the ROLLOUT, Roll"), vec![0..4, 9..13, 18..22]);
        assert_eq!(Found::new("Roll", true).ranges_in("roll the ROLLOUT, Roll"), vec![18..22]);
        assert_eq!(Found::new("", false).ranges_in("anything"), Vec::<Range<usize>>::new());
        // (Bytes and characters apart, after a letter of two bytes)
        assert_eq!(Found::new("ÉT", false).ranges_in("café été"), vec![6..9]);
        assert_eq!(Found::new("ÉT", false).char_ranges_in("café été"), vec![5..7]);
        // (None overlapping)
        assert_eq!(Found::new("aa", false).ranges_in("aaa"), vec![0..2]);
    }

    /// Marked, each place found is a span of its own set `found`, across spans too, the rest as
    /// it was, a link cut in two still one link.
    #[test]
    fn a_rich_text_marked_has_each_place_found_as_a_span_of_its_own() {
        let rich = RichText::new().text("Run the ").bold("roll").text("out now, ").link("rollout docs", "https://a.dev");
        let marked = rich.marked(&Found::new("rollout", false)).expect("found");
        assert_eq!(marked.plain_text(), rich.plain_text());
        let found: Vec<(&str, bool)> = marked.spans.iter().filter(|s| s.found).map(|s| (s.text.as_str(), s.link.is_some())).collect();
        assert_eq!(found, vec![("roll", false), ("out", false), ("rollout", true)]);
        let docs: Vec<&RichSpan> = marked.spans.iter().filter(|s| s.link.is_some()).collect();
        assert_eq!(docs.len(), 2);
        assert!(!docs[0].link_continued && docs[1].link_continued, "one link");
        assert!(rich.marked(&Found::new("nowhere", false)).is_none());
    }
}
