//! Sliders and drag values.
//!
//! Both take fine adjustment from the secondary (right) button: dragging with it moves the
//! value a tenth as fast, and a hundredth with Shift held. The button at a field's right end
//! types a value in instead (Enter or a click elsewhere sets it, Escape keeps the old one).

use crate::context::{CursorIcon, Id};
use crate::geom::{Rect, vec2};
use crate::input::{InputEvent, Key};
use crate::ui::{Response, Sense, Ui};
use std::ops::RangeInclusive;

/// Decimals to show for a value edited in steps of `speed`.
fn decimals_for(speed: f32) -> usize {
    if speed <= 0.0 {
        return 2;
    }
    (-speed.log10()).ceil().clamp(0.0, 4.0) as usize
}

/// `v` rounded to a multiple of `step` (a positive step), never -0.
fn snap(v: f32, step: f32) -> f32 {
    let v = if step > 0.0 { ((v as f64 / step as f64).round() * step as f64) as f32 } else { v };
    if v == 0.0 { 0.0 } else { v }
}

/// `v` shown with at least `min` decimals and up to `max` (trailing zeros past `min` dropped),
/// and no minus sign on a value that shows as zero.
fn format_value(v: f32, min: usize, max: usize) -> String {
    let mut s = format!("{:.*}", max.max(min), v);
    if let Some(dot) = s.find('.') {
        let keep = dot + 1 + min;
        while s.len() > keep && s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
    }
    if s.starts_with('-') && s[1..].chars().all(|c| c == '0' || c == '.') {
        s.remove(0);
    }
    s
}

/// Reads a typed value: a number, with a comma also accepted as the decimal point.
fn parse_value(text: &str) -> Option<f32> {
    let t = text.trim().replace(',', ".");
    t.parse::<f32>().ok().filter(|v| v.is_finite())
}

/// What a value field remembers while dragged: the value it's heading to before snapping (so
/// slow drags of under a step a frame still add up).
#[derive(Default, Clone, Copy)]
struct DragState {
    raw: f32,
    held: bool,
}

impl DragState {
    /// The drag state for this frame: starts from `value` when a drag begins.
    fn track(self, held: bool, value: f32) -> DragState {
        match (held, self.held) {
            (false, _) => DragState { raw: value, held: false },
            (true, false) => DragState { raw: value, held: true },
            (true, true) => self,
        }
    }
}

/// A UI's labelled rows' longest label (see `labeled_row`): this frame's so far, and the last
/// frame's, by the frame it was last seen in.
#[derive(Default, Clone, Copy)]
struct LabelWidths {
    frame: u64,
    now: f32,
    last: f32,
}

/// The share of a labelled row its label may take, least and most.
const LABEL_LEAST: f32 = 0.4;
const LABEL_MOST: f32 = 0.6;

/// What a value field remembers while a value is being typed into it.
#[derive(Default, Clone)]
struct TypeIn {
    text: Option<String>,
}

impl Ui<'_> {
    /// A full-width row: `text` on the left and the returned rect for the field on the right.
    /// The labels take as much of the row as this UI's longest needs (as last drawn: the rows
    /// in a panel all the same, their fields lined up), 40% to 60% of it (2026-11-30, Erik:
    /// panels set narrow cut long labels off). Without text the field takes the whole row.
    pub(crate) fn labeled_row(&mut self, text: &str) -> Rect {
        let theme = self.theme().clone();
        let row = self.allocate(vec2(f32::INFINITY, theme.row_height));
        if text.is_empty() {
            return row;
        }
        let galley = self.layout_text(text, theme.text_size, None);
        let want = galley.size.x + theme.item_spacing.x * 2.0;
        let frame = self.ctx.memory.frame;
        let st = self.ctx.state::<LabelWidths>(self.id.with("label widths"));
        if st.frame != frame {
            st.last = if st.frame + 1 == frame { st.now } else { 0.0 };
            st.now = 0.0;
            st.frame = frame;
        }
        st.now = st.now.max(want);
        let longest = st.last.max(want);
        let label_w = longest.clamp(row.width() * LABEL_LEAST, row.width() * LABEL_MOST).floor();
        let color = if self.enabled { theme.text } else { theme.weak_text };
        let clip_saved = self.clip;
        self.clip = self.clip.intersect(&Rect::from_min_max(row.min, vec2(row.min.x + label_w - 4.0, row.max.y)));
        self.paint_galley(vec2(row.min.x, row.center().y - galley.size.y * 0.5), &galley, color);
        self.clip = clip_saved;
        Rect::from_min_max(vec2(row.min.x + label_w, row.min.y), row.max)
    }

    /// Draws a value field: background, an optional fill fraction and the value text.
    fn paint_value_field(&mut self, rect: Rect, r: &Response, fill: Option<f32>, text: &str) {
        let theme = self.theme().clone();
        let active = r.is_pointer_down;
        let bg = if r.hovered || active { theme.field_bg_hovered } else { theme.field_bg };
        self.paint_rect(rect, bg, theme.radius);
        if let Some(f) = fill {
            let w = (rect.width() * f.clamp(0.0, 1.0)).max(0.0);
            if w > 0.5 {
                let c = if r.enabled { theme.accent.alpha(0.55) } else { theme.accent.alpha(0.25) };
                self.paint_rect(Rect::from_min_size(rect.min, vec2(w, rect.height())), c, theme.radius);
            }
        }
        if active {
            self.paint_stroke(rect, theme.field_border_focused, theme.radius, 1.0);
        }
        let galley = self.layout_text(text, theme.text_size, None);
        let color = if r.enabled { theme.text } else { theme.weak_text };
        self.paint_galley(rect.center() - galley.size * 0.5, &galley, color);
    }

    /// A value field's type-in button (at the field's right end) and, while typing, its text
    /// field. Returns the field's rect left for the value and, when a typed value was just
    /// entered, that value. While typing, the whole field is the text field (`typing` = true).
    fn value_type_in(&mut self, field: Rect, id: Id, shown: &str) -> (Rect, Option<f32>, bool) {
        let type_id = id.with("type-in");
        let edit_id = id.with("type-in text");
        let mut st: TypeIn = self.ctx.state::<TypeIn>(type_id).clone();
        let mut entered = None;
        if let Some(mut text) = st.text.take() {
            let escape = self.ctx.input.events.iter().any(|e| matches!(e, InputEvent::Key(Key::Escape)));
            let r = self.text_field_at(field, edit_id, &mut text, "", false);
            if escape {
                // Keep the old value
            } else if r.lost_focus || !self.ctx.has_focus(edit_id) {
                entered = parse_value(&text);
            } else {
                st.text = Some(text);
            }
            if st.text.is_none() {
                self.ctx.surrender_focus(edit_id);
            }
            *self.ctx.state::<TypeIn>(type_id) = st;
            return (field, entered, true);
        }
        let side = field.height();
        let button = Rect::from_min_max(vec2(field.max.x - side, field.min.y), field.max);
        let rest = Rect::from_min_max(field.min, vec2(button.min.x - 2.0, field.max.y));
        let r = self.interact(button, type_id, Sense::CLICK);
        let theme = self.theme().clone();
        let bg = if r.hovered { theme.field_bg_hovered.lerp(theme.text, 0.12) } else { theme.field_bg };
        self.paint_rect(button, bg, theme.radius);
        // A text caret (I-beam): "type a value"
        let c = button.center();
        let ink = if r.enabled { if r.hovered { theme.strong_text } else { theme.weak_text } } else { theme.weak_text.alpha(0.5) };
        let h = (side * 0.5).round();
        self.paint_rect(Rect::from_min_size(vec2(c.x - 0.75, c.y - h * 0.5), vec2(1.5, h)), ink, 0.0);
        self.paint_rect(Rect::from_min_size(vec2(c.x - 3.0, c.y - h * 0.5), vec2(6.0, 1.5)), ink, 0.0);
        self.paint_rect(Rect::from_min_size(vec2(c.x - 3.0, c.y + h * 0.5 - 1.5), vec2(6.0, 1.5)), ink, 0.0);
        if r.clicked {
            st.text = Some(shown.to_string());
            self.ctx.request_focus(edit_id);
        }
        *self.ctx.state::<TypeIn>(type_id) = st;
        (rest, None, false)
    }

    /// A slider: click or drag to set `value` within `range`; drag with the secondary button
    /// for fine adjustment (Shift finer still). `text` labels the row.
    pub fn slider(&mut self, value: &mut f32, range: RangeInclusive<f32>, text: &str) -> Response {
        let row = self.labeled_row(text);
        let id = self.next_id();
        let (lo, hi) = (*range.start(), *range.end());
        let decimals = decimals_for((hi - lo) / 1000.0);
        let step = 10f32.powi(-(decimals as i32));
        let shown = format_value(*value, decimals, decimals + 2);
        let (field, entered, typing) = self.value_type_in(row, id, &shown);
        if typing {
            let mut r = Response { id, rect: row, enabled: self.enabled, ..Default::default() };
            if let Some(v) = entered {
                let v = snap(v.clamp(lo.min(hi), hi.max(lo)), 0.0);
                r.changed = v != *value;
                *value = v;
            }
            return r;
        }
        let mut r = self.interact(field, id, Sense::DRAG);
        let drag_id = id.with("drag");
        let mut ds = self.ctx.state::<DragState>(drag_id).track(r.is_pointer_down && r.secondary_drag, *value);
        if r.secondary_drag && r.is_pointer_down {
            // Relative and slow: a tenth (a hundredth with Shift) of the pointer's movement
            let k = if self.ctx.input.modifiers.shift { 0.01 } else { 0.1 };
            let per_point = (hi - lo) / field.width().max(1.0);
            ds.raw = (ds.raw + r.drag_delta.x * per_point * k).clamp(lo.min(hi), hi.max(lo));
            let v = snap(ds.raw, step * k);
            if v != *value {
                *value = v;
                r.changed = true;
            }
        } else if r.is_pointer_down || r.pressed {
            if let Some(p) = self.ctx.input.pointer {
                let t = ((p.x - field.min.x) / field.width().max(1.0)).clamp(0.0, 1.0);
                let v = snap(lo + (hi - lo) * t, step);
                if v != *value {
                    *value = v;
                    r.changed = true;
                }
            }
        }
        *self.ctx.state::<DragState>(drag_id) = ds;
        if r.hovered && r.enabled {
            self.set_cursor_icon(CursorIcon::ResizeHorizontal);
        }
        let fill = if hi > lo { (*value - lo) / (hi - lo) } else { 0.0 };
        self.paint_value_field(field, &r, Some(fill), &format_value(*value, decimals, decimals + 2));
        r
    }

    /// A value changed by dragging left and right (`speed` per point; Shift ×10, Ctrl ×0.1;
    /// with the secondary button ×0.1, and ×0.01 with Shift), kept within `range` when given.
    /// Dragged values land on multiples of the step they're dragged in. `text` labels the row.
    pub fn drag_value(&mut self, value: &mut f32, speed: f32, range: Option<RangeInclusive<f32>>, text: &str) -> Response {
        let row = self.labeled_row(text);
        let id = self.next_id();
        let decimals = decimals_for(speed);
        let max_decimals = (decimals_for(speed * 0.01) + 1).min(6);
        let clamp = |v: f32| match &range {
            Some(rg) => v.clamp(*rg.start(), *rg.end()),
            None => v,
        };
        let shown = format_value(*value, decimals, max_decimals);
        let (field, entered, typing) = self.value_type_in(row, id, &shown);
        if typing {
            let mut r = Response { id, rect: row, enabled: self.enabled, ..Default::default() };
            if let Some(v) = entered {
                let v = snap(clamp(v), 0.0);
                r.changed = v != *value;
                *value = v;
            }
            return r;
        }
        let mut r = self.interact(field, id, Sense::DRAG);
        let drag_id = id.with("drag");
        let mut ds = self.ctx.state::<DragState>(drag_id).track(r.is_pointer_down, *value);
        if r.is_pointer_down {
            let m = self.ctx.input.modifiers;
            let k = match (r.secondary_drag, m.shift, m.command) {
                (true, true, _) => 0.01,
                (true, false, _) => 0.1,
                (false, true, _) => 10.0,
                (false, false, true) => 0.1,
                (false, false, false) => 1.0,
            };
            if r.drag_delta.x != 0.0 {
                ds.raw = clamp(ds.raw + r.drag_delta.x * speed * k);
                let v = snap(clamp(snap(ds.raw, speed * k)), 0.0);
                if v != *value {
                    *value = v;
                    r.changed = true;
                }
            }
        }
        *self.ctx.state::<DragState>(drag_id) = ds;
        if r.hovered && r.enabled {
            self.set_cursor_icon(CursorIcon::ResizeHorizontal);
        }
        let fill = range.as_ref().and_then(|rg| {
            let (lo, hi) = (*rg.start(), *rg.end());
            (hi > lo).then(|| (*value - lo) / (hi - lo))
        });
        self.paint_value_field(field, &r, fill, &format_value(*value, decimals, max_decimals));
        r
    }
}

#[cfg(test)]
mod tests {
    use crate::context::Context;
    use crate::geom::{Rect, Vec2, vec2};
    use crate::input::{ButtonState, InputEvent, Key, UiInput};

    fn run(ctx: &mut Context, pointer: Vec2, button: ButtonState, f: impl FnOnce(&mut crate::Ui)) {
        ctx.begin_frame(UiInput { pointer: Some(pointer), primary: button, ..Default::default() });
        {
            let mut ui = ctx.ui(Rect::from_min_size(Vec2::ZERO, vec2(200.0, 200.0)), "t");
            f(&mut ui);
        }
        ctx.end_frame();
    }

    #[test]
    fn slider_follows_the_pointer() {
        let mut ctx = Context::new();
        let mut v = 0.0;
        // No label: the field spans the row, less the type-in button at its right end
        let width = 200.0 - ctx.theme.row_height - 2.0;
        run(&mut ctx, vec2(width * 0.75, 10.0), ButtonState { down: true, pressed: true, released: false }, |ui| {
            ui.slider(&mut v, 0.0..=10.0, "");
        });
        assert!((v - 7.5).abs() < 0.01, "{v}");
    }

    #[test]
    fn drag_value_moves_by_speed_and_clamps() {
        let mut ctx = Context::new();
        let mut v = 1.0;
        let down = ButtonState { down: true, pressed: false, released: false };
        run(&mut ctx, vec2(50.0, 10.0), ButtonState { down: true, pressed: true, released: false }, |ui| {
            ui.drag_value(&mut v, 0.1, Some(0.0..=3.0), "");
        });
        run(&mut ctx, vec2(60.0, 10.0), down, |ui| {
            ui.drag_value(&mut v, 0.1, Some(0.0..=3.0), "");
        });
        assert!((v - 2.0).abs() < 1e-4, "{v}");
        run(&mut ctx, vec2(200.0, 10.0), down, |ui| {
            ui.drag_value(&mut v, 0.1, Some(0.0..=3.0), "");
        });
        assert_eq!(v, 3.0);
    }

    fn frame(ctx: &mut Context, input: UiInput, f: impl FnOnce(&mut crate::Ui)) {
        ctx.begin_frame(input);
        {
            let mut ui = ctx.ui(Rect::from_min_size(Vec2::ZERO, vec2(200.0, 200.0)), "t");
            f(&mut ui);
        }
        ctx.end_frame();
    }

    fn at(x: f32, primary: ButtonState, secondary: ButtonState) -> UiInput {
        UiInput { pointer: Some(vec2(x, 10.0)), primary, secondary, ..Default::default() }
    }

    const UP: ButtonState = ButtonState { down: false, pressed: false, released: false };
    const PRESS: ButtonState = ButtonState { down: true, pressed: true, released: false };
    const HOLD: ButtonState = ButtonState { down: true, pressed: false, released: false };
    const RELEASE: ButtonState = ButtonState { down: false, pressed: false, released: true };

    #[test]
    fn dragging_up_to_zero_never_gives_minus_zero() {
        let mut ctx = Context::new();
        let mut v = -0.3;
        frame(&mut ctx, at(50.0, PRESS, UP), |ui| {
            ui.drag_value(&mut v, 0.1, None, "");
        });
        frame(&mut ctx, at(53.0, HOLD, UP), |ui| {
            ui.drag_value(&mut v, 0.1, None, "");
        });
        assert_eq!(v, 0.0);
        assert!(v.is_sign_positive(), "{v:?}");
        assert_eq!(super::format_value(-0.00001, 3, 5), "0.00001".replace("0.00001", "-0.00001"));
        assert_eq!(super::format_value(-0.000001, 3, 5), "0.000");
        assert_eq!(super::format_value(0.25, 3, 5), "0.250");
        assert_eq!(super::format_value(0.25034, 3, 5), "0.25034");
    }

    #[test]
    fn secondary_drag_is_finer_and_adds_up_slow_moves() {
        let mut ctx = Context::new();
        let mut v = 1.0;
        frame(&mut ctx, at(50.0, UP, PRESS), |ui| {
            ui.drag_value(&mut v, 0.1, None, "");
        });
        // A tenth as fast: 10 points move it by 0.1
        frame(&mut ctx, at(60.0, UP, HOLD), |ui| {
            ui.drag_value(&mut v, 0.1, None, "");
        });
        assert!((v - 1.1).abs() < 1e-6, "{v}");
        // Moves of under a step a frame still add up
        for i in 1..=4 {
            frame(&mut ctx, at(60.0 + i as f32 * 0.25, UP, HOLD), |ui| {
                ui.drag_value(&mut v, 0.1, None, "");
            });
        }
        assert!((v - 1.11).abs() < 1e-6, "{v}");
        frame(&mut ctx, at(61.0, UP, RELEASE), |ui| {
            ui.drag_value(&mut v, 0.1, None, "");
        });
        // The slider keeps its value under a secondary press (no jump to the pointer)
        let mut s = 5.0;
        frame(&mut ctx, at(20.0, UP, PRESS), |ui| {
            ui.slider(&mut s, 0.0..=10.0, "");
        });
        assert_eq!(s, 5.0);
    }

    #[test]
    fn typing_a_value_sets_it_and_escape_keeps_the_old_one() {
        let mut ctx = Context::new();
        let mut v = 2.0;
        // The type-in button is the square at the field's right end (rows are 200 wide)
        let button_x = 195.0;
        frame(&mut ctx, at(button_x, PRESS, UP), |ui| {
            ui.drag_value(&mut v, 0.01, Some(-5.0..=5.0), "");
        });
        frame(&mut ctx, at(button_x, RELEASE, UP), |ui| {
            ui.drag_value(&mut v, 0.01, Some(-5.0..=5.0), "");
        });
        let typed = |ctx: &mut Context, v: &mut f32, events: Vec<InputEvent>| {
            let mut input = at(button_x, UP, UP);
            input.events = events;
            let mut changed = false;
            frame(ctx, input, |ui| changed = ui.drag_value(v, 0.01, Some(-5.0..=5.0), "").changed);
            changed
        };
        // Everything is selected on the first frame, so typing replaces it
        typed(&mut ctx, &mut v, vec![]);
        typed(&mut ctx, &mut v, vec![InputEvent::Text("-1,25".into())]);
        assert_eq!(v, 2.0, "not set until entered");
        assert!(typed(&mut ctx, &mut v, vec![InputEvent::Key(Key::Enter)]));
        assert_eq!(v, -1.25);
        // Escape keeps the old value
        frame(&mut ctx, at(button_x, PRESS, UP), |ui| {
            ui.drag_value(&mut v, 0.01, Some(-5.0..=5.0), "");
        });
        frame(&mut ctx, at(button_x, RELEASE, UP), |ui| {
            ui.drag_value(&mut v, 0.01, Some(-5.0..=5.0), "");
        });
        typed(&mut ctx, &mut v, vec![]);
        typed(&mut ctx, &mut v, vec![InputEvent::Text("9".into())]);
        typed(&mut ctx, &mut v, vec![InputEvent::Key(Key::Escape)]);
        assert_eq!(v, -1.25);
        // Values typed past the range are kept in it
        frame(&mut ctx, at(button_x, PRESS, UP), |ui| {
            ui.drag_value(&mut v, 0.01, Some(-5.0..=5.0), "");
        });
        frame(&mut ctx, at(button_x, RELEASE, UP), |ui| {
            ui.drag_value(&mut v, 0.01, Some(-5.0..=5.0), "");
        });
        typed(&mut ctx, &mut v, vec![]);
        typed(&mut ctx, &mut v, vec![InputEvent::Text("12".into()), InputEvent::Key(Key::Enter)]);
        assert_eq!(v, 5.0);
    }
}
