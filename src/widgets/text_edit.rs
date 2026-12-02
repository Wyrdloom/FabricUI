//! Text fields: caret, selection, clipboard, any Unicode text.

use crate::context::CursorIcon;
use crate::geom::{Rect, vec2};
use crate::input::{InputEvent, Key};
use crate::ui::{Response, Sense, Ui};

#[derive(Default, Clone, Debug)]
struct EditState {
    /// Caret and selection anchor, in characters.
    cursor: usize,
    anchor: usize,
    /// Horizontal scroll of single-line text, in points.
    scroll: f32,
    had_focus: bool,
    blink_start: f64,
}

/// The cluster boundaries around character `i`: where the cluster holding it (or ending before
/// it) starts, and where the next one starts. A caret steps, and Backspace and Delete remove,
/// a whole cluster: an emoji with its skin tone, a letter with its accent.
fn prev_boundary(text: &str, i: usize) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let i = i.min(chars.len());
    if i == 0 {
        return 0;
    }
    crate::text::cluster_starts(&chars)[i - 1]
}

fn next_boundary(text: &str, i: usize) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let starts = crate::text::cluster_starts(&chars);
    (i + 1..chars.len()).find(|&j| starts[j] == j).unwrap_or(chars.len()).max(i.min(chars.len()))
}

/// Character `i`, moved back to the start of the cluster it's inside.
fn snap(text: &str, i: usize) -> usize {
    let chars: Vec<char> = text.chars().collect();
    crate::text::cluster_starts(&chars).get(i).copied().unwrap_or(i)
}

fn byte_at(s: &str, char_index: usize) -> usize {
    s.char_indices().nth(char_index).map(|(b, _)| b).unwrap_or(s.len())
}

/// Applies the frame's key and text events to `text`. Returns (changed, finished).
fn apply_events(text: &mut String, st: &mut EditState, events: &[InputEvent], shift: bool, command: bool, multiline: bool, copied: &mut Option<String>) -> (bool, bool) {
    let mut changed = false;
    let mut finished = false;
    let len = |t: &String| t.chars().count();
    let sel = |st: &EditState| (st.cursor.min(st.anchor), st.cursor.max(st.anchor));
    let delete_sel = |text: &mut String, st: &mut EditState| -> bool {
        let (a, b) = sel(st);
        if a == b {
            return false;
        }
        let (ba, bb) = (byte_at(text, a), byte_at(text, b));
        text.replace_range(ba..bb, "");
        st.cursor = a;
        st.anchor = a;
        true
    };
    let insert = |text: &mut String, st: &mut EditState, s: &str| {
        let s: String = if multiline { s.to_string() } else { s.replace(['\n', '\r'], " ") };
        let b = byte_at(text, st.cursor);
        text.insert_str(b, &s);
        st.cursor += s.chars().count();
        st.anchor = st.cursor;
    };
    for e in events {
        match e {
            InputEvent::Text(t) => {
                if t.chars().all(|c| !c.is_control() || (multiline && c == '\n')) {
                    delete_sel(text, st);
                    insert(text, st, t);
                    changed = true;
                }
            }
            InputEvent::Paste(t) => {
                delete_sel(text, st);
                insert(text, st, t);
                changed = true;
            }
            InputEvent::Key(k) => {
                let n = len(text);
                let move_to = |st: &mut EditState, to: usize| {
                    st.cursor = to.min(n);
                    if !shift {
                        st.anchor = st.cursor;
                    }
                };
                match k {
                    Key::Left => {
                        let (a, b) = sel(st);
                        if a != b && !shift {
                            st.cursor = a;
                            st.anchor = a;
                        } else {
                            move_to(st, prev_boundary(text, st.cursor));
                        }
                    }
                    Key::Right => {
                        let (a, b) = sel(st);
                        if a != b && !shift {
                            st.cursor = b;
                            st.anchor = b;
                        } else {
                            move_to(st, next_boundary(text, st.cursor));
                        }
                    }
                    Key::Home | Key::Up => move_to(st, 0),
                    Key::End | Key::Down => move_to(st, n),
                    Key::Backspace => {
                        if !delete_sel(text, st) && st.cursor > 0 {
                            let from = prev_boundary(text, st.cursor);
                            let (ba, bb) = (byte_at(text, from), byte_at(text, st.cursor));
                            text.replace_range(ba..bb, "");
                            st.cursor = from;
                            st.anchor = st.cursor;
                        }
                        changed = true;
                    }
                    Key::Delete => {
                        if !delete_sel(text, st) && st.cursor < n {
                            let to = next_boundary(text, st.cursor);
                            let (ba, bb) = (byte_at(text, st.cursor), byte_at(text, to));
                            text.replace_range(ba..bb, "");
                        }
                        changed = true;
                    }
                    Key::Enter => {
                        if multiline {
                            delete_sel(text, st);
                            insert(text, st, "\n");
                            changed = true;
                        } else {
                            finished = true;
                        }
                    }
                    Key::Escape | Key::Tab => finished = true,
                    Key::A if command => {
                        st.anchor = 0;
                        st.cursor = n;
                    }
                    Key::C | Key::X if command => {
                        let (a, b) = sel(st);
                        if a != b {
                            *copied = Some(text.chars().skip(a).take(b - a).collect());
                            if *k == Key::X {
                                delete_sel(text, st);
                                changed = true;
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    (changed, finished)
}

impl Ui<'_> {
    fn text_edit_impl(&mut self, text: &mut String, hint: &str, multiline: bool, rows: usize) -> Response {
        let theme = self.theme().clone();
        let pad = theme.button_padding;
        let line_h = self.ctx.fonts.line_height(crate::text::FontId::DEFAULT, theme.text_size);
        let h = if multiline { line_h * rows.max(1) as f32 + pad.y * 2.0 } else { theme.row_height };
        let rect = self.allocate(vec2(f32::INFINITY, h));
        let id = self.next_id();
        self.text_field_at(rect, id, text, hint, multiline)
    }

    /// A text field drawn in `rect` (already allocated) with its own `id`.
    pub(crate) fn text_field_at(&mut self, rect: Rect, id: crate::context::Id, text: &mut String, hint: &str, multiline: bool) -> Response {
        let theme = self.theme().clone();
        let pad = theme.button_padding;
        let mut r = self.interact(rect, id, Sense::FOCUS);
        let inner = rect.expand(-pad.x.min(6.0));
        let wrap = if multiline { Some(inner.width()) } else { None };
        let galley = self.layout_text(text, theme.text_size, wrap);
        let text_origin_y = if multiline { inner.min.y } else { rect.center().y - galley.line_height * 0.5 };

        let mut st: EditState = self.ctx.state::<EditState>(id).clone();
        let focused = self.ctx.has_focus(id);
        let now = self.ctx.input.time;
        if focused && !st.had_focus {
            // Focus just arrived: select everything for a quick replace
            st.anchor = 0;
            st.cursor = text.chars().count();
            st.blink_start = now;
        }
        // Clicking places the caret (the click that gives focus selects everything instead);
        // dragging extends the selection
        let just_focused = focused && !st.had_focus;
        if (r.is_pointer_down || r.pressed) && !just_focused
            && let Some(p) = self.ctx.input.pointer {
                let c = galley.char_at(vec2(p.x - inner.min.x + st.scroll, p.y - text_origin_y));
                st.cursor = snap(text, c);
                if r.pressed && !self.ctx.input.modifiers.shift {
                    st.anchor = c;
                }
                st.blink_start = now;
            }
        let mut text_changed = false;
        if focused {
            let events = std::mem::take(&mut self.ctx.input.events);
            let m = self.ctx.input.modifiers;
            let mut copied = None;
            let (changed, finished) = apply_events(text, &mut st, &events, m.shift, m.command, multiline, &mut copied);
            self.ctx.input.events = events;
            if copied.is_some() {
                self.ctx.output.copied_text = copied;
            }
            if changed {
                text_changed = true;
                st.blink_start = now;
            }
            if finished {
                self.ctx.surrender_focus(id);
            }
        }
        let n = text.chars().count();
        st.cursor = st.cursor.min(n);
        st.anchor = st.anchor.min(n);
        let focused_now = self.ctx.has_focus(id);
        r.lost_focus = st.had_focus && !focused_now;
        r.has_focus = focused_now;
        r.changed = text_changed;
        st.had_focus = focused_now;

        // Draw
        let galley = if text_changed { self.layout_text(text, theme.text_size, wrap) } else { galley };
        let bg = if r.hovered || focused_now { theme.field_bg_hovered } else { theme.field_bg };
        self.paint_rect(rect, bg, theme.radius);
        if focused_now {
            self.paint_stroke(rect, theme.field_border_focused, theme.radius, 1.0);
        }
        let caret = galley.caret_pos(st.cursor);
        if !multiline {
            // Keep the caret in view
            let view = inner.width();
            if caret.x - st.scroll > view - 2.0 {
                st.scroll = caret.x - view + 2.0;
            } else if caret.x - st.scroll < 0.0 {
                st.scroll = caret.x;
            }
            st.scroll = st.scroll.clamp(0.0, (galley.size.x - view + 2.0).max(0.0));
        } else {
            st.scroll = 0.0;
        }
        let origin = vec2(inner.min.x - st.scroll, text_origin_y);
        let saved = self.clip;
        self.clip = self.clip.intersect(&inner.expand(1.0));
        if focused_now && st.cursor != st.anchor {
            // One rectangle per span on screen: right-to-left text can split a selection
            let (a, b) = (st.cursor.min(st.anchor), st.cursor.max(st.anchor));
            for sr in galley.selection_rects(a, b) {
                self.paint_rect(sr.translate(origin), theme.selection, 2.0);
            }
        }
        if text.is_empty() && !hint.is_empty() {
            let hg = self.layout_text(hint, theme.text_size, wrap);
            self.paint_galley(origin, &hg, theme.weak_text.alpha(0.6));
        } else {
            let color = if r.enabled { theme.text } else { theme.weak_text };
            self.paint_galley(origin, &galley, color);
        }
        if focused_now && ((now - st.blink_start) % 1.0) < 0.55 {
            let c = Rect::from_min_size(vec2(origin.x + caret.x, origin.y + caret.y), vec2(1.5, galley.line_height));
            self.paint_rect(c, theme.strong_text, 0.0);
        }
        self.clip = saved;
        if focused_now {
            self.ctx.output.needs_repaint = true;
        }
        if r.hovered {
            self.set_cursor_icon(CursorIcon::Text);
        }
        *self.ctx.state::<EditState>(id) = st;
        r
    }

    /// A one-line text field. `hint` shows while it's empty. `changed()` reports edits;
    /// `lost_focus` is set when editing finishes (Enter, Escape, Tab or a click elsewhere).
    pub fn text_edit(&mut self, text: &mut String, hint: &str) -> Response {
        self.text_edit_impl(text, hint, false, 1)
    }

    /// A text field `rows` lines tall that wraps and accepts Enter.
    pub fn text_edit_multiline(&mut self, text: &mut String, hint: &str, rows: usize) -> Response {
        self.text_edit_impl(text, hint, true, rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(text: &mut String, st: &mut EditState, ev: &[InputEvent], shift: bool, command: bool) -> Option<String> {
        let mut copied = None;
        apply_events(text, st, ev, shift, command, false, &mut copied);
        copied
    }

    #[test]
    fn typing_moving_and_deleting() {
        let mut t = String::from("héllo");
        let mut st = EditState { cursor: 5, anchor: 5, ..Default::default() };
        keys(&mut t, &mut st, &[InputEvent::Text("!".into())], false, false);
        assert_eq!(t, "héllo!");
        keys(&mut t, &mut st, &[InputEvent::Key(Key::Home), InputEvent::Key(Key::Right), InputEvent::Key(Key::Delete)], false, false);
        assert_eq!(t, "hllo!", "deletes the multi-byte é");
        keys(&mut t, &mut st, &[InputEvent::Key(Key::Backspace)], false, false);
        assert_eq!(t, "llo!");
        assert_eq!(st.cursor, 0);
    }

    #[test]
    fn selection_copy_cut_and_replace() {
        let mut t = String::from("abcdef");
        let mut st = EditState { cursor: 1, anchor: 1, ..Default::default() };
        keys(&mut t, &mut st, &[InputEvent::Key(Key::Right), InputEvent::Key(Key::Right)], true, false);
        assert_eq!((st.anchor, st.cursor), (1, 3));
        let copied = keys(&mut t, &mut st, &[InputEvent::Key(Key::C)], false, true);
        assert_eq!(copied.as_deref(), Some("bc"));
        keys(&mut t, &mut st, &[InputEvent::Text("X".into())], false, false);
        assert_eq!(t, "aXdef");
        keys(&mut t, &mut st, &[InputEvent::Key(Key::A)], false, true);
        let cut = keys(&mut t, &mut st, &[InputEvent::Key(Key::X)], false, true);
        assert_eq!((cut.as_deref(), t.as_str()), (Some("aXdef"), ""));
    }

    #[test]
    fn carets_and_deletion_take_a_whole_emoji_or_accented_letter() {
        // A thumbs up with a skin tone, a flag, and e with a combining accent
        let mut t = String::from("👍🏽🇺🇸e\u{0301}");
        let mut st = EditState { cursor: 6, anchor: 6, ..Default::default() };
        keys(&mut t, &mut st, &[InputEvent::Key(Key::Backspace)], false, false);
        assert_eq!((t.as_str(), st.cursor), ("👍🏽🇺🇸", 4), "the accented letter goes whole");
        keys(&mut t, &mut st, &[InputEvent::Key(Key::Left)], false, false);
        assert_eq!(st.cursor, 2, "past the whole flag");
        keys(&mut t, &mut st, &[InputEvent::Key(Key::Backspace)], false, false);
        assert_eq!((t.as_str(), st.cursor), ("🇺🇸", 0), "the thumb and its skin tone go together");
        keys(&mut t, &mut st, &[InputEvent::Key(Key::Delete)], false, false);
        assert_eq!(t, "");
        // A click inside a cluster lands at its start
        assert_eq!(snap("e\u{0301}x", 1), 0);
        assert_eq!(next_boundary("ab", 1), 2);
        assert_eq!(prev_boundary("ab", 9), 1, "a caret past the end steps back from the end");
    }

    #[test]
    fn single_line_turns_pasted_newlines_into_spaces() {
        let mut t = String::new();
        let mut st = EditState::default();
        keys(&mut t, &mut st, &[InputEvent::Paste("a\nb".into())], false, false);
        assert_eq!(t, "a b");
    }
}
