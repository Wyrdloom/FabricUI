//! A number field with steppers, as a web page's `<input type="number">`: the number as typed, with − and + buttons
//! beside it (and Up and Down while it has focus) stepping it within a range.

use crate::geom::{Rect, vec2};
use crate::input::Key;
use crate::ui::{Direction, Ui};
use crate::{Response, Role};
use std::ops::RangeInclusive;

/// The number `text` holds, when it holds one (thousands may be separated by commas).
fn number_of(text: &str) -> Option<f64> {
    let v: f64 = text.trim().replace(',', "").parse().ok()?;
    v.is_finite().then_some(v)
}

/// `at` stepped `by` steps of `step` within `range`, landing on a multiple of `step` from the range's start (from 0
/// when it has no start: a range open below). The range's ends hold it whichever way round they're given, and one
/// that's NaN doesn't (`f64::clamp` panics on either); what can't be worked out is `at`, never NaN or infinite.
fn stepped(at: f64, by: i64, step: f64, range: &RangeInclusive<f64>) -> f64 {
    let a = if range.start().is_nan() { f64::NEG_INFINITY } else { *range.start() };
    let b = if range.end().is_nan() { f64::INFINITY } else { *range.end() };
    let (lo, hi) = (a.min(b), a.max(b));
    let from = if lo.is_finite() { lo } else { 0.0 };
    let landed = from + ((at - from) / step).round() * step;
    let next = (landed + by as f64 * step).max(lo).min(hi);
    if next.is_finite() { next } else { at }
}

/// A number shown without a fraction when it has none (one past what a whole number type holds as it's written).
fn shown(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 { format!("{}", v as i64) } else { format!("{v}") }
}

impl Ui<'_> {
    /// A number field with steppers across the available width: `text` as typed (empty shows `empty` in it, faint, and
    /// steps from it), with − and + buttons after it (and Up and Down while it has focus) stepping it by `step` within
    /// `range`. A screen reader hears it as a spin button named `label`. Changed when typed in or stepped.
    pub fn number_field(&mut self, text: &mut String, empty: f64, range: RangeInclusive<f64>, step: f64, label: &str) -> Response {
        let t = self.theme().clone();
        let w = self.available_width();
        let side = t.row_height.max(t.text_size + t.button_padding.y * 2.0);
        let gap = t.item_spacing.x;
        let start = self.cursor();
        let field_w = (w - (side + gap) * 2.0).max(side);
        let mut r = self.child_ui(Rect::from_min_size(start, vec2(field_w, side)), Direction::Vertical).text_edit(text, &shown(empty));
        let mut by: i64 = 0;
        if r.has_focus {
            if self.consume_key(Key::Up) {
                by += 1;
            }
            if self.consume_key(Key::Down) {
                by -= 1;
            }
        }
        let buttons = Rect::from_min_size(vec2(start.x + field_w + gap, start.y), vec2(side * 2.0 + gap, side));
        self.child_ui(buttons, Direction::Horizontal { wrap: false }).push_id("steps", |ui| {
            for (glyph, name, sign) in [("−", "Less", -1), ("+", "More", 1)] {
                let b = ui.button(glyph);
                if let Some(node) = ui.access_get(b.id) {
                    node.label = format!("{name}: {label}");
                }
                if b.clicked() {
                    by += sign;
                }
            }
        });
        if by != 0 && step > 0.0 && step.is_finite() {
            let at = number_of(text).unwrap_or(empty);
            let next = shown(stepped(at, by, step, &range));
            if next != *text {
                *text = next;
                r.changed = true;
            }
        }
        if let Some(node) = self.access_get(r.id) {
            node.label = label.to_string();
            node.role = Role::SpinButton;
            node.numeric = Some(crate::access::Numeric { value: number_of(text).unwrap_or(empty), min: Some(*range.start()), max: Some(*range.end()), step: Some(step) });
        }
        self.allocate(vec2(w, side));
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Harness;

    #[test]
    fn steps_land_on_the_step_within_the_range() {
        let range = 10.0..=3600.0;
        assert_eq!(stepped(300.0, 1, 10.0, &range), 310.0);
        assert_eq!(stepped(304.0, -1, 10.0, &range), 290.0);
        assert_eq!(stepped(3600.0, 1, 10.0, &range), 3600.0);
        assert_eq!(stepped(10.0, -3, 10.0, &range), 10.0);
        assert_eq!(number_of("300,000"), Some(300_000.0));
        assert_eq!(number_of("lots"), None);
    }

    /// A range with no ends, given the wrong way round, or that isn't a number steps to a number, never to NaN or
    /// a panic (an open range stepped to NaN, which was written into the field; the others panicked).
    #[test]
    fn a_range_open_reversed_or_not_a_number_still_steps_to_a_number() {
        assert_eq!(stepped(5.0, 1, 1.0, &(f64::NEG_INFINITY..=f64::INFINITY)), 6.0);
        assert_eq!(stepped(5.0, -1, 2.0, &(f64::NEG_INFINITY..=4.0)), 4.0);
        assert_eq!(stepped(5.0, 1, 1.0, &(10.0..=0.0)), 6.0);
        assert_eq!(stepped(50.0, 1, 1.0, &(10.0..=0.0)), 10.0);
        assert_eq!(stepped(5.0, 1, 1.0, &(f64::NAN..=f64::NAN)), 6.0);
        assert_eq!(stepped(5.0, 1, 1.0, &(0.0..=f64::NAN)), 6.0);
        assert_eq!(stepped(f64::MAX, 1, f64::MAX, &(f64::NEG_INFINITY..=f64::INFINITY)), f64::MAX);
        assert_eq!(shown(1e30), "1000000000000000000000000000000");
        assert_eq!(shown(-3.0), "-3");
        let mut h = Harness::new_state(
            |ui, text: &mut String| {
                ui.number_field(text, 5.0, f64::NEG_INFINITY..=f64::INFINITY, 1.0, "Any");
            },
            String::new(),
        );
        h.click(Role::Button, "More: Any");
        assert_eq!(h.state(), "6");
    }

    /// Typed in, or stepped by its buttons (from what it shows faintly while empty), within its range.
    #[test]
    fn a_number_is_typed_or_stepped_by_its_buttons() {
        let mut h = Harness::new_state(
            |ui, text: &mut String| {
                ui.number_field(text, 300.0, 10.0..=3600.0, 10.0, "Seconds");
            },
            String::new(),
        );
        h.click(Role::Button, "More: Seconds");
        assert_eq!(h.state(), "310");
        h.click(Role::Button, "Less: Seconds").click(Role::Button, "Less: Seconds");
        assert_eq!(h.state(), "290");
        assert_eq!(h.get(Role::SpinButton, "Seconds").numeric.as_ref().map(|n| n.value), Some(290.0));
    }
}
