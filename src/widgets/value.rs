//! Sliders and drag values.
//!
//! Both take fine adjustment from the secondary (right) button: dragging with it moves the
//! value a tenth as fast, and a hundredth with Shift held. The button at a field's right end
//! types a value in instead (Enter or a click elsewhere sets it, Escape keeps the old one).
//!
//! From the keyboard (once Tab reaches them): the arrow keys step the value, Page Up and Page
//! Down by ten steps, Home and End go to the range's ends, and Enter types a value in.

use crate::access::{AccessAction, Numeric, Role};
use crate::context::{CursorIcon, Id};
use crate::geom::{Rect, Vec2, vec2};
use crate::input::{InputEvent, Key};
use crate::ui::{Response, Sense, Ui, finite_or};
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

/// `v` kept within `lo..=hi`, whichever way round they're given; an end that's NaN (a range
/// from no data) doesn't hold it. (`f32::clamp` panics on either.)
fn clamp_to(v: f32, lo: f32, hi: f32) -> f32 {
    let (lo, hi) = (lo.min(hi), hi.max(lo));
    // (`min` and `max` give the other end when one is NaN, so only both NaN is left)
    if lo.is_nan() { v } else { v.max(lo).min(hi) }
}

/// How far `lo` is from `hi`, in f64: a range wider than f32 holds (`-f32::MAX..=f32::MAX`) is
/// infinite as an f32, and a value worked out from it would be infinite or NaN.
fn span(lo: f32, hi: f32) -> f64 {
    hi as f64 - lo as f64
}

/// The share of the way from `lo` to `hi` that `v` is (0 when they're the same), in f64 as `span`.
fn fraction(v: f32, lo: f32, hi: f32) -> f32 {
    let s = span(lo, hi);
    if s > 0.0 { ((v as f64 - lo as f64) / s) as f32 } else { 0.0 }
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
    /// A secondary press has gone past the threshold, and its movement so far was counted (or
    /// a value was typed in while it was held, and its movement so far dropped).
    moved: bool,
    /// A key, a screen reader or a typed value set the value while held: a slider's primary
    /// drag, which puts the value under the pointer, leaves it until the pointer moves from
    /// where it was when the value was set (`keyed_at`), so the value set is shown at least
    /// the frame it was set in, even when the pointer moved that frame.
    keyed: bool,
    keyed_at: Option<Vec2>,
}

impl DragState {
    /// The drag state for this frame: starts from `value` when a drag begins.
    fn track(self, held: bool, value: f32) -> DragState {
        match (held, self.held) {
            (false, _) => DragState { raw: value, held: false, ..Default::default() },
            (true, false) => DragState { raw: value, held: true, ..Default::default() },
            (true, true) => self,
        }
    }

    /// The value was set outright (a key, a screen reader, a typed value) to `value` with the
    /// pointer at `pointer`: a drag held goes on from it, not from where it was heading before
    /// (which would put it back as soon as the pointer moves).
    fn set(&mut self, value: f32, pointer: Option<Vec2>) {
        self.raw = value;
        self.keyed = self.held;
        self.keyed_at = pointer;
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
pub(crate) const LABEL_LEAST: f32 = 0.4;
const LABEL_MOST: f32 = 0.6;

/// What a value field remembers while a value is being typed into it, and the frame it was
/// last drawn in (a field not drawn last frame forgets what was being typed).
#[derive(Default, Clone)]
struct TypeIn {
    text: Option<String>,
    frame: u64,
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
        // (A row whose width isn't a number gives its label none: `clamp` panics on NaN ends)
        let width = finite_or(row.width(), 0.0).max(0.0);
        let label_w = longest.clamp(width * LABEL_LEAST, width * LABEL_MOST).floor();
        // (A fitted box round it is told how wide the row is with the label whole)
        if galley.size.x > label_w - 4.0 {
            self.note_narrowed(want / LABEL_MOST, width);
        }
        self.row_label(text, galley, Rect::from_min_max(row.min, vec2(row.min.x + label_w - 4.0, row.max.y)));
        Rect::from_min_max(vec2(row.min.x + label_w, row.min.y), row.max)
    }

    /// A label and field in a horizontal row, `label_w` and `field_w` wide whole: their row, as wide as both and never
    /// wider than the room it has (what's left of a row that doesn't wrap, or a row's width: they ran on past it), and
    /// how wide the label is in it. Narrowed, the label gives way first, down to `LABEL_LEAST` of the row, the field
    /// keeping its width as far as it can (the label took it all, leaving the field none). A fitted box round it is
    /// told how much wider it is whole.
    pub(crate) fn fitted_field_row(&mut self, label_w: f32, field_w: f32, height: f32) -> (Rect, f32) {
        let room = match self.layout.dir {
            crate::ui::Direction::Horizontal { wrap: false } => self.available_width(),
            _ => self.layout.max_rect.width(),
        };
        let row = self.allocate(vec2((label_w + field_w).min(finite_or(room, label_w + field_w).max(0.0)), height));
        let w = row.width();
        self.note_narrowed(label_w + field_w, w);
        let label_w = if label_w + field_w > w + 0.5 { label_w.min((w - field_w).max(w * LABEL_LEAST)) } else { label_w };
        (row, label_w)
    }

    /// A field's label (`text`, laid out as `galley`) at the left of `rect`, in its middle: ending with "…" inside it
    /// when it's wider (it ran on under the field), its whole text then its tooltip. The field after it is named with
    /// all of it for a screen reader.
    pub(crate) fn row_label(&mut self, text: &str, galley: crate::text::Galley, rect: Rect) {
        let theme = self.theme().clone();
        let color = if self.enabled { theme.text } else { theme.weak_text };
        let room = rect.width().max(0.0);
        let cut = galley.size.x > room + 0.5;
        let galley = if cut { self.layout_text_fitted(text, theme.text_size, room).0 } else { galley };
        let clip_saved = self.clip;
        self.clip = self.clip.intersect(&rect);
        self.paint_galley(vec2(rect.min.x, rect.center().y - galley.size.y * 0.5), &galley, color);
        self.clip = clip_saved;
        if cut {
            // (Its id from its place, not the next automatic one, so the field's id stays as it was whether it's cut)
            let id = self.id.with(("row label", self.counter));
            let r = self.interact(rect, id, Sense::HOVER);
            self.tooltip(&r, text);
        }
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
    /// entered, that value. While typing, the whole field is the text field (`typing` = true);
    /// ended by focus going elsewhere, the value field is drawn again that frame (`typing` =
    /// false, with the value entered).
    fn value_type_in(&mut self, field: Rect, id: Id, shown: &str) -> (Rect, Option<f32>, bool) {
        let type_id = id.with("type-in");
        let edit_id = id.with("type-in text");
        let frame = self.ctx.memory.frame;
        let mut st: TypeIn = self.ctx.take_state::<TypeIn>(type_id);
        // (Hidden while typing: what was typed is dropped, not entered when it's drawn again)
        if st.frame + 1 < frame {
            st.text = None;
        }
        st.frame = frame;
        let mut entered = None;
        // Focus went elsewhere since the last frame (a click, Tab, a screen reader): the typed
        // value is entered, and the field is drawn as a value field again this same frame, so
        // its drag goes on with the pointer's movement and its node is there for a screen reader
        if st.text.is_some() && !self.ctx.has_focus(edit_id) {
            entered = st.text.take().and_then(|t| parse_value(&t));
        }
        if let Some(mut text) = st.text.take() {
            // Escape keeps the old value when it's what ends the edit: an Enter before it enters
            // the value (the field leaves the events after the one that ends it). The field has
            // the keyboard here: an Escape after focus moved on (a Tab, a click) isn't the
            // typing's, and the value was entered as focus left (above)
            let escape = self.events().iter().find_map(|e| match e {
                InputEvent::Key(Key::Escape) => Some(true),
                InputEvent::Key(Key::Enter) => Some(false),
                _ => None,
            }) == Some(true);
            let r = self.text_field_at(field, edit_id, &mut text, "", false);
            if escape {
                // Keep the old value. The Escape was for the typing: it doesn't go on to close a
                // dialog or popup the field is in (the text field leaves it for others)
                self.consume_key(Key::Escape);
            } else if r.lost_focus || !self.ctx.has_focus(edit_id) {
                entered = parse_value(&text);
            } else {
                st.text = Some(text);
            }
            if st.text.is_none() {
                // Ended from the keyboard (Enter, Escape) with nothing else taking focus: back to
                // the value field it was typed into, its ring shown as it was, so the keyboard
                // goes on from there
                if self.ctx.has_focus(edit_id) || self.ctx.focused().is_none() {
                    self.ctx.request_focus(id);
                }
            } else {
                *self.ctx.state::<TypeIn>(type_id) = st;
            }
            return (field, entered, true);
        }
        let side = field.height();
        let button = Rect::from_min_max(vec2(field.max.x - side, field.min.y), field.max);
        let rest = Rect::from_min_max(field.min, vec2(button.min.x - 2.0, field.max.y));
        let r = self.interact(button, type_id, Sense::CLICK_NO_TAB);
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
            // A new type-in: nothing to undo from the last one
            self.forget_text_field(edit_id);
            self.ctx.request_focus(edit_id);
            *self.ctx.state::<TypeIn>(type_id) = st;
        }
        (rest, entered, false)
    }

    /// The secondary button's movement along a value field this frame: none until the press
    /// goes past the threshold (a right-click's tremor is a click, opening a context menu, and
    /// changes nothing), then all of it from where it was pressed (only that frame's after a
    /// value was typed in while held), then frame by frame.
    fn secondary_move(&self, r: &Response, ds: &mut DragState) -> f32 {
        if !self.secondary_dragged(r.id) {
            return 0.0;
        }
        if ds.moved {
            return r.drag_delta.x;
        }
        ds.moved = true;
        self.ctx.input.pointer.map_or(0.0, |p| p.x - self.ctx.memory.drag_origin.x)
    }

    /// A value field's drag state in a frame a value is being typed into it (the field isn't
    /// drawn, so its drag isn't tracked): let go meanwhile, the drag ends, so a press after the
    /// typing starts a new one; and a value entered while it's held is where the drag goes on
    /// from. A secondary press still held has its movement until the field is drawn again
    /// dropped, as it is once it went past the threshold before the typing: the typed value
    /// holds with the pointer still, and past the threshold only movement after the typing
    /// counts (not all of it from the press). Whether letting go is a click is still the
    /// threshold's (`interact`), so one let go without passing it opens a context menu.
    fn type_in_drag(&mut self, id: Id, entered: Option<f32>) {
        let mem = &self.ctx.memory;
        let button = if mem.active_secondary { self.ctx.input.secondary } else { self.ctx.input.primary };
        let still = mem.active == Some(id) && button.down;
        let secondary = mem.active == Some(id) && mem.active_secondary;
        let pointer = self.ctx.input.pointer;
        let ds = self.ctx.state::<DragState>(id.with("drag"));
        ds.held &= still;
        ds.moved |= secondary && still;
        if let Some(v) = entered {
            ds.set(v, pointer);
        }
    }

    /// Starts typing a value into the field `id` (Enter on a focused field).
    fn start_type_in(&mut self, id: Id, shown: &str) {
        let frame = self.ctx.memory.frame;
        *self.ctx.state::<TypeIn>(id.with("type-in")) = TypeIn { text: Some(shown.to_string()), frame };
        // A new type-in: nothing to undo from the last one
        self.forget_text_field(id.with("type-in text"));
        self.ctx.request_focus_visible(id.with("type-in text"));
    }

    /// The keyboard's and a screen reader's changes to a focused value field: the value moved
    /// by `step` (or set), kept within `lo..=hi`. Returns the new value when it was adjusted
    /// and changed (never just rounded), and whether Enter asked to type a value in.
    fn value_keys(&mut self, id: Id, focused: bool, value: f32, step: f32, lo: f32, hi: f32) -> (Option<f32>, bool) {
        if !self.enabled {
            return (None, false);
        }
        let mut v = value;
        // Whether anything adjusted it, and whether it was last set outright (an end, a number)
        // rather than stepped, which keeps it unrounded
        let (mut adjusted, mut exact) = (false, false);
        if let Some(a) = self.take_access_request(id, |a| matches!(a, AccessAction::Increment | AccessAction::Decrement | AccessAction::SetNumber(_) | AccessAction::SetValue(_))) {
            adjusted = true;
            (v, exact) = match a {
                AccessAction::Increment => (v + step, false),
                AccessAction::Decrement => (v - step, false),
                // (As an f32: a finite f64 past its range is infinite, and NaN is no number)
                AccessAction::SetNumber(n) => (Some(n as f32).filter(|n| n.is_finite()).unwrap_or(v), true),
                AccessAction::SetValue(s) => (parse_value(&s).unwrap_or(v), true),
                _ => (v, exact),
            };
        }
        let mut type_in = false;
        if focused {
            let m = self.ctx.input.modifiers;
            let fine = if m.shift { 0.1 } else { 1.0 };
            for (key, by) in [(Key::Left, -1.0), (Key::Down, -1.0), (Key::Right, 1.0), (Key::Up, 1.0), (Key::PageDown, -10.0), (Key::PageUp, 10.0)] {
                // (Plain, or with Shift: with Alt, Ctrl or Command they're the app's shortcuts)
                while self.consume_plain_key(key) {
                    v += step * by * fine;
                    (adjusted, exact) = (true, false);
                }
            }
            if self.consume_plain_key(Key::Home) && lo.is_finite() {
                (v, adjusted, exact) = (lo, true, true);
            }
            if self.consume_plain_key(Key::End) && hi.is_finite() {
                (v, adjusted, exact) = (hi, true, true);
            }
            type_in = self.consume_plain_key(Key::Enter);
        }
        if !adjusted {
            return (None, type_in);
        }
        // Rounded first, so the range's ends hold
        let v = if exact { v } else { snap(v, step * 0.1) };
        let v = clamp_to(v, lo, hi);
        // (Never NaN or infinite: a step past f32's range in a field with no ends)
        if !v.is_finite() {
            return (None, type_in);
        }
        ((v != value).then_some(v), type_in)
    }

    /// A slider: click or drag to set `value` within `range`; drag with the secondary button
    /// for fine adjustment (Shift finer still). `text` labels the row.
    pub fn slider(&mut self, value: &mut f32, range: RangeInclusive<f32>, text: &str) -> Response {
        let row = self.labeled_row(text);
        let id = self.next_id();
        // (A range end that isn't a finite number, from no data, say: 0 to 1 in its place)
        let (lo, hi) = (finite_or(*range.start(), 0.0), finite_or(*range.end(), 1.0));
        let decimals = decimals_for((span(lo, hi) / 1000.0) as f32);
        let step = 10f32.powi(-(decimals as i32));
        let shown = format_value(*value, decimals, decimals + 2);
        let (field, entered, typing) = self.value_type_in(row, id, &shown);
        if typing {
            let mut r = Response { id, rect: row, enabled: self.enabled, ..Default::default() };
            if let Some(v) = entered {
                let v = snap(clamp_to(v, lo, hi), 0.0);
                r.changed = v != *value;
                *value = v;
            }
            self.type_in_drag(id, entered.map(|_| *value));
            return r;
        }
        // Keys first: the field takes clicks, which would take Enter as one
        let (keyed, type_in) = self.value_keys(id, self.ctx.has_focus(id), *value, ((span(lo, hi) / 100.0).abs() as f32).max(step), lo, hi);
        let mut r = self.interact(field, id, Sense::DRAG_TAB);
        // A value typed in, entered as focus went elsewhere this frame
        let typed = entered.map(|v| snap(clamp_to(v, lo, hi), 0.0));
        if let Some(v) = typed {
            r.changed = v != *value;
            *value = v;
        }
        if let Some(v) = keyed {
            *value = v;
            r.changed = true;
        }
        if type_in {
            // The value as the keys before Enter left it
            self.start_type_in(id, &format_value(*value, decimals, decimals + 2));
        }
        let drag_id = id.with("drag");
        // (Let go too: the pointer can move in the frame it's let go)
        let held = r.is_pointer_down || r.drag_released;
        let mut ds = self.ctx.state::<DragState>(drag_id).track(held, *value);
        // A key, a screen reader or a typed value changing it while held (as a desktop slider
        // does): the drag goes on from the value set, not from where it was heading before
        // (which put it back the next frame); the primary button's, which puts the value under
        // the pointer, once the pointer moves from where it was when the value was set
        if keyed.is_some() || typed.is_some() {
            ds.set(*value, self.ctx.input.pointer);
        }
        if r.secondary_drag && held {
            // Relative and slow: a tenth (a hundredth with Shift) of the pointer's movement
            let k = if self.ctx.input.modifiers.shift { 0.01 } else { 0.1 };
            let per_point = span(lo, hi) / field.width().max(1.0) as f64;
            let dx = self.secondary_move(&r, &mut ds);
            if dx != 0.0 {
                ds.raw = clamp_to((ds.raw as f64 + dx as f64 * per_point * k as f64) as f32, lo, hi);
                let v = clamp_to(snap(ds.raw, step * k), lo, hi);
                if v != *value {
                    *value = v;
                    r.changed = true;
                }
            }
        } else if r.primary_held()
            && let Some(p) = self.ctx.input.pointer
            && !(ds.keyed && ds.keyed_at == Some(p)) {
                ds.keyed = false;
                let t = ((p.x - field.min.x) / field.width().max(1.0)).clamp(0.0, 1.0);
                let v = clamp_to(snap((lo as f64 + span(lo, hi) * t as f64) as f32, step), lo, hi);
                if v != *value {
                    *value = v;
                    r.changed = true;
                }
            }
        // (Let go, the next press starts again from the value, the frame after or not)
        ds.held &= r.is_pointer_down;
        *self.ctx.state::<DragState>(drag_id) = ds;
        if r.hovered && r.enabled {
            self.set_cursor_icon(CursorIcon::ResizeHorizontal);
        }
        let fill = fraction(*value, lo, hi);
        let shown = format_value(*value, decimals, decimals + 2);
        self.paint_value_field(field, &r, Some(fill), &shown);
        let node = self.access(&r, Role::Slider, text);
        node.value = Some(shown);
        node.numeric = Some(Numeric { value: *value as f64, min: Some(lo as f64), max: Some(hi as f64), step: Some(step as f64) });
        r
    }

    /// A value along a track with a thumb, as a web page's range input is drawn: pressed or
    /// dragged anywhere on it, or moved by the keys (the arrows a `step`, Page Up and Down ten,
    /// Home and End to the ends), landing on multiples of `step` from the range's start. It
    /// shows no text: `label` names it for a screen reader, so a label beside it says what it
    /// is. As wide as `width` (or the room left, when less).
    pub fn range_slider(&mut self, value: &mut f32, range: RangeInclusive<f32>, step: f32, width: f32, label: &str) -> Response {
        let theme = self.theme().clone();
        let (lo, hi) = (finite_or(*range.start(), 0.0), finite_or(*range.end(), 1.0));
        let (lo, hi) = if lo <= hi { (lo, hi) } else { (hi, lo) };
        let step = if step.is_finite() && step > 0.0 { step } else { ((hi - lo) / 100.0).max(f32::MIN_POSITIVE) };
        let w = finite_or(width, 200.0).max(0.0).min(self.available_width().max(0.0));
        let rect = self.allocate(vec2(w, theme.row_height));
        let id = self.next_id();
        // Lands on the steps from the start, within the range
        let land = |v: f32| clamp_to(lo + ((v - lo) / step).round() * step, lo, hi);
        let (keyed, _) = self.value_keys(id, self.ctx.has_focus(id), *value, step, lo, hi);
        let mut r = self.interact(rect, id, Sense::DRAG_TAB);
        if let Some(v) = keyed.map(land).filter(|v| v != value) {
            *value = v;
            r.changed = true;
        }
        let radius = (theme.row_height * 0.32).round();
        let (left, right) = (rect.min.x + radius, rect.max.x - radius);
        if r.primary_held()
            && let Some(p) = self.ctx.input.pointer
        {
            let t = ((p.x - left) / (right - left).max(1.0)).clamp(0.0, 1.0);
            let v = land(lo + (hi - lo) * t);
            if v != *value {
                *value = v;
                r.changed = true;
            }
        }
        if r.hovered && r.enabled {
            self.set_cursor_icon(CursorIcon::PointingHand);
        }
        let fill = fraction(*value, lo, hi);
        let y = rect.center().y;
        let track_h = (radius * 0.5).max(2.0);
        let accent = if r.enabled { theme.accent } else { theme.weak_text };
        self.paint_rect(Rect::from_min_max(vec2(left, y - track_h / 2.0), vec2(right, y + track_h / 2.0)), theme.field_bg, track_h / 2.0);
        let x = left + (right - left) * fill;
        self.paint_rect(Rect::from_min_max(vec2(left, y - track_h / 2.0), vec2(x, y + track_h / 2.0)), accent, track_h / 2.0);
        let thumb = Rect::from_min_max(vec2(x - radius, y - radius), vec2(x + radius, y + radius));
        self.paint_rect(thumb, accent, radius);
        self.paint_stroke(thumb, theme.panel_bg, radius, 1.0);
        let decimals = decimals_for(step);
        let node = self.access(&r, Role::Slider, label);
        node.value = Some(format_value(*value, decimals, decimals));
        node.numeric = Some(Numeric { value: *value as f64, min: Some(lo as f64), max: Some(hi as f64), step: Some(step as f64) });
        r
    }

    /// A value changed by dragging left and right (`speed` per point; Shift ×10, Ctrl ×0.1;
    /// with the secondary button ×0.1, and ×0.01 with Shift), kept within `range` when given.
    /// Dragged values land on multiples of the step they're dragged in. `text` labels the row.
    pub fn drag_value(&mut self, value: &mut f32, speed: f32, range: Option<RangeInclusive<f32>>, text: &str) -> Response {
        let row = self.labeled_row(text);
        let id = self.next_id();
        // (A speed that isn't a positive number would make the value NaN, or never move it)
        let speed = if speed.is_finite() && speed > 0.0 { speed } else { 1.0 };
        let decimals = decimals_for(speed);
        let max_decimals = (decimals_for(speed * 0.01) + 1).min(6);
        let clamp = |v: f32| match &range {
            Some(rg) => clamp_to(v, *rg.start(), *rg.end()),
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
            self.type_in_drag(id, entered.map(|_| *value));
            return r;
        }
        let (lo, hi) = range.as_ref().map_or((f32::NEG_INFINITY, f32::INFINITY), |rg| (*rg.start(), *rg.end()));
        // Keys first: the field takes clicks, which would take Enter as one
        let (keyed, type_in) = self.value_keys(id, self.ctx.has_focus(id), *value, speed * 10.0, lo, hi);
        let mut r = self.interact(field, id, Sense::DRAG_TAB);
        // A value typed in, entered as focus went elsewhere this frame
        let typed = entered.map(|v| snap(clamp(v), 0.0));
        if let Some(v) = typed {
            r.changed = v != *value;
            *value = v;
        }
        if let Some(v) = keyed {
            *value = v;
            r.changed = true;
        }
        if type_in {
            // The value as the keys before Enter left it
            self.start_type_in(id, &format_value(*value, decimals, max_decimals));
        }
        let drag_id = id.with("drag");
        // (Let go too: the pointer can move in the frame it's let go)
        let held = r.is_pointer_down || r.drag_released;
        let mut ds = self.ctx.state::<DragState>(drag_id).track(held, *value);
        // A key, a screen reader or a typed value changing it while held: the drag goes on from
        // the value set (as in `slider`)
        if keyed.is_some() || typed.is_some() {
            ds.set(*value, self.ctx.input.pointer);
        }
        if held {
            let m = self.ctx.input.modifiers;
            let k = match (r.secondary_drag, m.shift, m.command) {
                (true, true, _) => 0.01,
                (true, false, _) => 0.1,
                (false, true, _) => 10.0,
                (false, false, true) => 0.1,
                (false, false, false) => 1.0,
            };
            let dx = if r.secondary_drag { self.secondary_move(&r, &mut ds) } else { r.drag_delta.x };
            if dx != 0.0 {
                ds.raw = clamp(ds.raw + dx * speed * k);
                let v = snap(clamp(snap(ds.raw, speed * k)), 0.0);
                // (Never NaN or infinite: from a value that was, or past f32's range)
                if !ds.raw.is_finite() || !v.is_finite() {
                    ds.raw = *value;
                } else if v != *value {
                    *value = v;
                    r.changed = true;
                }
            }
        }
        // (Let go, the next press starts again from the value, the frame after or not)
        ds.held &= r.is_pointer_down;
        *self.ctx.state::<DragState>(drag_id) = ds;
        if r.hovered && r.enabled {
            self.set_cursor_icon(CursorIcon::ResizeHorizontal);
        }
        let fill = range.as_ref().and_then(|rg| {
            let (lo, hi) = (*rg.start(), *rg.end());
            (hi > lo).then(|| fraction(*value, lo, hi))
        });
        let shown = format_value(*value, decimals, max_decimals);
        self.paint_value_field(field, &r, fill, &shown);
        let node = self.access(&r, Role::SpinButton, text);
        node.value = Some(shown);
        node.numeric = Some(Numeric { value: *value as f64, min: range.as_ref().map(|r| *r.start() as f64), max: range.as_ref().map(|r| *r.end() as f64), step: Some(speed as f64) });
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
    fn a_range_slider_lands_on_its_steps_from_the_pointer_and_the_keys() {
        let mut ctx = Context::new();
        let mut v = 100.0;
        // The track runs between the thumb's radius in from each end of 200 points
        let r = (ctx.theme.row_height * 0.32).round();
        let x = r + (200.0 - 2.0 * r) * 0.52;
        run(&mut ctx, vec2(x, 10.0), ButtonState { down: true, pressed: true, released: false }, |ui| {
            ui.range_slider(&mut v, 80.0..=160.0, 5.0, 200.0, "Text size");
        });
        assert_eq!(v, 120.0);
        // Focused, the arrows move it a step and End to its end
        let mut id = None;
        frame(&mut ctx, UiInput::default(), |ui| {
            id = Some(ui.range_slider(&mut v, 80.0..=160.0, 5.0, 200.0, "Text size").id);
        });
        ctx.request_focus(id.unwrap());
        frame(&mut ctx, UiInput { events: vec![InputEvent::Key(Key::Right)], ..Default::default() }, |ui| {
            ui.range_slider(&mut v, 80.0..=160.0, 5.0, 200.0, "Text size");
        });
        assert_eq!(v, 125.0);
        let mut node = None;
        frame(&mut ctx, UiInput { events: vec![InputEvent::Key(Key::End)], ..Default::default() }, |ui| {
            let r = ui.range_slider(&mut v, 80.0..=160.0, 5.0, 200.0, "Text size");
            node = ui.access_get(r.id).cloned();
        });
        assert_eq!(v, 160.0);
        let node = node.unwrap();
        assert_eq!((node.role, node.label.as_str()), (crate::access::Role::Slider, "Text size"));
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

    /// The pointer can move in the frame the button is let go, with no held frame since the
    /// press: that move counts, with either button. The slider: to where it was let go, as a
    /// press there would put it.
    #[test]
    fn a_sliders_move_in_the_frame_the_button_is_let_go_counts() {
        let mut ctx = Context::new();
        let mut direct = 0.0;
        frame(&mut ctx, at(150.0, PRESS, UP), |ui| {
            ui.slider(&mut direct, 0.0..=100.0, "");
        });
        frame(&mut ctx, at(150.0, RELEASE, UP), |ui| {
            ui.slider(&mut direct, 0.0..=100.0, "");
        });
        let mut ctx = Context::new();
        let mut s = 0.0;
        frame(&mut ctx, at(50.0, PRESS, UP), |ui| {
            ui.slider(&mut s, 0.0..=100.0, "");
        });
        let pressed = s;
        frame(&mut ctx, at(150.0, RELEASE, UP), |ui| {
            ui.slider(&mut s, 0.0..=100.0, "");
        });
        assert!(direct > pressed, "{direct} {pressed}");
        assert_eq!(s, direct);
        // Its fine adjustment, with the secondary button
        let mut s = 5.0;
        frame(&mut ctx, at(50.0, UP, PRESS), |ui| {
            ui.slider(&mut s, 0.0..=10.0, "");
        });
        frame(&mut ctx, at(150.0, UP, RELEASE), |ui| {
            ui.slider(&mut s, 0.0..=10.0, "");
        });
        assert!(s > 5.0 && s < 6.0, "{s}");
    }

    /// A key or a screen reader changing a value field held by the pointer (2026-12-03): the
    /// next held frame put back where the drag was heading before. A relative drag goes on from
    /// the value set; a slider's primary drag, which puts the value under the pointer, leaves it
    /// until the pointer moves. (A primary press takes focus from it, so only a screen reader
    /// reaches it then; the secondary button leaves the keys theirs.)
    #[test]
    fn a_value_set_while_its_field_is_held_is_kept() {
        use crate::access::{AccessAction, AccessRequest};
        use crate::context::Id;
        let with = |events: Vec<InputEvent>, input: UiInput| UiInput { events, ..input };
        let right = || vec![InputEvent::Key(Key::Right)];
        let set = |id: Id, n: f64| vec![InputEvent::Access(AccessRequest { target: id, action: AccessAction::SetNumber(n) })];
        for slider in [false, true] {
            let mut ctx = Context::new();
            let mut v = 5.0;
            let id = std::cell::Cell::new(Id::new(0));
            let draw = |ctx: &mut Context, input: UiInput, v: &mut f32| frame(ctx, input, |ui| {
                id.set(if slider { ui.slider(v, 0.0..=100.0, "") } else { ui.drag_value(v, 1.0, None, "") }.id);
            });
            // Focused by Tab; a secondary drag (a tenth of the pointer's movement)
            draw(&mut ctx, with(vec![InputEvent::Key(Key::Tab)], at(50.0, UP, UP)), &mut v);
            draw(&mut ctx, at(50.0, UP, PRESS), &mut v);
            draw(&mut ctx, at(70.0, UP, HOLD), &mut v);
            let dragged = v - 5.0;
            assert!(dragged > 0.0, "slider {slider}: {v}");
            draw(&mut ctx, with(right(), at(70.0, UP, HOLD)), &mut v);
            let keyed = v;
            assert!(keyed > 5.0 + dragged, "slider {slider}: {keyed}");
            draw(&mut ctx, at(70.0, UP, HOLD), &mut v);
            draw(&mut ctx, at(90.0, UP, HOLD), &mut v);
            assert!((v - (keyed + dragged)).abs() < 1e-3, "slider {slider}: the drag goes on from the key's value: {v}");
            draw(&mut ctx, at(90.0, UP, RELEASE), &mut v);

            // A primary drag, and a screen reader setting it
            draw(&mut ctx, at(50.0, PRESS, UP), &mut v);
            draw(&mut ctx, at(60.0, HOLD, UP), &mut v);
            draw(&mut ctx, with(set(id.get(), 3.0), at(60.0, HOLD, UP)), &mut v);
            assert_eq!(v, 3.0, "slider {slider}");
            draw(&mut ctx, at(60.0, HOLD, UP), &mut v);
            assert_eq!(v, 3.0, "slider {slider}: kept while the pointer is still");
            draw(&mut ctx, at(70.0, HOLD, UP), &mut v);
            if slider {
                assert!(v > 30.0, "then under the pointer again: {v}");
            } else {
                assert_eq!(v, 13.0, "the drag goes on from the value set");
            }
        }
    }

    /// A screen reader setting a slider held by the primary button in a frame the pointer
    /// moved (2026-12-03): the value went under the pointer that same frame, so the value set
    /// was never shown. It's kept until the pointer moves from where it was when it was set.
    #[test]
    fn a_value_set_in_a_frame_the_pointer_moves_is_kept_that_frame() {
        use crate::access::{AccessAction, AccessRequest};
        use crate::context::Id;
        let mut ctx = Context::new();
        let mut v = 5.0;
        let id = std::cell::Cell::new(Id::new(0));
        let draw = |ctx: &mut Context, input: UiInput, v: &mut f32| frame(ctx, input, |ui| id.set(ui.slider(v, 0.0..=100.0, "").id));
        draw(&mut ctx, at(50.0, PRESS, UP), &mut v);
        draw(&mut ctx, at(60.0, HOLD, UP), &mut v);
        let under = v;
        let set = vec![InputEvent::Access(AccessRequest { target: id.get(), action: AccessAction::SetNumber(3.0) })];
        draw(&mut ctx, UiInput { events: set, ..at(61.0, HOLD, UP) }, &mut v);
        assert_eq!(v, 3.0, "the value set, though the pointer moved that frame");
        draw(&mut ctx, at(61.0, HOLD, UP), &mut v);
        assert_eq!(v, 3.0, "kept while the pointer stays where it was");
        draw(&mut ctx, at(62.0, HOLD, UP), &mut v);
        assert!(v > under, "then under the pointer again: {v}");
    }

    /// A value typed into a field held by the pointer (2026-12-03): the drag went on from where
    /// it was heading before the typing, and the typed value was lost at the next movement; and
    /// let go while typing, a press just after the typing ended went on with that old drag.
    #[test]
    fn a_value_typed_in_while_its_field_is_held_is_where_the_drag_goes_on_from() {
        use crate::input::Modifiers;
        let with = |events: Vec<InputEvent>, input: UiInput| UiInput { events, ..input };
        let typed = |text: &str| {
            vec![
                UiInput { events: vec![InputEvent::Key(Key::A)], modifiers: Modifiers::COMMAND, ..Default::default() },
                UiInput { events: vec![InputEvent::Text(text.into())], ..Default::default() },
                UiInput { events: vec![InputEvent::Key(Key::Enter)], ..Default::default() },
            ]
        };
        // Held with the secondary button (a primary press takes the field's focus): what a drag
        // of 10 points after the typed 50 gives, at least and most
        for (slider, least, most) in [(true, 50.1, 51.0), (false, 51.0, 51.0)] {
            let mut ctx = Context::new();
            let mut v = 5.0;
            let draw = |ctx: &mut Context, input: UiInput, v: &mut f32| frame(ctx, input, |ui| {
                if slider { ui.slider(v, 0.0..=100.0, "") } else { ui.drag_value(v, 1.0, None, "") };
            });
            let held = |x: f32, b: ButtonState| at(x, UP, b);
            draw(&mut ctx, with(vec![InputEvent::Key(Key::Tab)], at(50.0, UP, UP)), &mut v);
            draw(&mut ctx, held(50.0, PRESS), &mut v);
            draw(&mut ctx, held(70.0, HOLD), &mut v);
            assert!(v > 5.0, "slider {slider}: {v}");
            // Enter types a value in, still held
            draw(&mut ctx, with(vec![InputEvent::Key(Key::Enter)], held(70.0, HOLD)), &mut v);
            for input in typed("50") {
                draw(&mut ctx, UiInput { events: input.events, modifiers: input.modifiers, ..held(70.0, HOLD) }, &mut v);
            }
            assert_eq!(v, 50.0, "slider {slider}");
            draw(&mut ctx, held(70.0, HOLD), &mut v);
            draw(&mut ctx, held(80.0, HOLD), &mut v);
            assert!(v >= least && v <= most, "slider {slider}: the drag goes on from the typed value: {v}");
            draw(&mut ctx, held(80.0, RELEASE), &mut v);
            draw(&mut ctx, at(80.0, UP, UP), &mut v);
            assert!(v >= least && v <= most, "slider {slider}: kept when let go: {v}");
        }
        // Let go while typing, and pressed again the frame after the typing ends: a new drag,
        // from the typed value (the secondary button's of all its movement past the threshold;
        // a slider's primary press puts the value under the pointer, even where the pointer was
        // as the typing ended)
        let width = 200.0 - Context::new().theme.row_height - 2.0;
        let cases: [(bool, bool, &[f32], f32); 4] = [
            (false, true, &[50.0, 52.0, 70.0], 52.0),
            (false, false, &[50.0, 70.0], 70.0),
            (true, true, &[50.0, 52.0, 70.0], 50.0 + 20.0 * 100.0 / width * 0.1),
            (true, false, &[70.0, 70.0], 70.0 * 100.0 / width),
        ];
        for (slider, secondary, xs, want) in cases {
            let mut ctx = Context::new();
            let mut v = 5.0;
            let draw = |ctx: &mut Context, input: UiInput, v: &mut f32| frame(ctx, input, |ui| {
                if slider { ui.slider(v, 0.0..=100.0, "") } else { ui.drag_value(v, 1.0, None, "") };
            });
            let held = |x: f32, b: ButtonState| if secondary { at(x, UP, b) } else { at(x, b, UP) };
            // (Held with the secondary button, which leaves the field the keys: a primary press
            // takes its focus)
            draw(&mut ctx, with(vec![InputEvent::Key(Key::Tab)], at(50.0, UP, UP)), &mut v);
            draw(&mut ctx, at(50.0, UP, PRESS), &mut v);
            draw(&mut ctx, at(70.0, UP, HOLD), &mut v);
            draw(&mut ctx, with(vec![InputEvent::Key(Key::Enter)], at(70.0, UP, HOLD)), &mut v);
            draw(&mut ctx, at(70.0, UP, RELEASE), &mut v);
            for input in typed("50") {
                draw(&mut ctx, UiInput { events: input.events, modifiers: input.modifiers, ..at(70.0, UP, UP) }, &mut v);
            }
            assert_eq!(v, 50.0, "slider {slider} secondary {secondary}");
            draw(&mut ctx, held(xs[0], PRESS), &mut v);
            for &x in &xs[1..] {
                draw(&mut ctx, held(x, HOLD), &mut v);
            }
            // (A slider snaps a primary drag to its step, a tenth here)
            assert!((v - want).abs() < 0.06, "slider {slider} secondary {secondary}: a new drag from the typed value: {v}, not {want}");
        }
    }

    /// A type-in ended by focus going elsewhere (Tab, a click, a screen reader) (2026-12-03): the
    /// frame it ended in still drew the type-in, so the drag's movement that frame was lost and
    /// the field had no node, and a screen reader's request for it the next frame was dropped.
    #[test]
    fn a_type_in_ended_by_focus_moving_on_draws_its_field_that_frame() {
        use crate::access::{AccessAction, AccessRequest, Role};
        use crate::context::FrameOutput;
        for slider in [false, true] {
            let mut ctx = Context::new();
            let mut v = 5.0;
            let draw = |ctx: &mut Context, input: UiInput, v: &mut f32| -> FrameOutput {
                ctx.run(input, Rect::from_min_size(Vec2::ZERO, vec2(200.0, 200.0)), |ui| {
                    if slider { ui.slider(v, 0.0..=100.0, "") } else { ui.drag_value(v, 1.0, None, "") };
                    ui.button("Next");
                })
            };
            let role = if slider { Role::Slider } else { Role::SpinButton };
            let with = |events: Vec<InputEvent>, input: UiInput| UiInput { events, ..input };
            let out = draw(&mut ctx, with(vec![InputEvent::Key(Key::Tab)], at(50.0, UP, UP)), &mut v);
            let id = out.access.find(role, "").unwrap().id;
            // Held with the secondary button (a primary press takes the field's focus), Enter
            // types a value in and Tab moves on to Next, still held
            draw(&mut ctx, at(50.0, UP, PRESS), &mut v);
            draw(&mut ctx, at(70.0, UP, HOLD), &mut v);
            draw(&mut ctx, with(vec![InputEvent::Key(Key::Enter)], at(70.0, UP, HOLD)), &mut v);
            draw(&mut ctx, with(vec![InputEvent::Key(Key::Tab)], at(70.0, UP, HOLD)), &mut v);
            let before = v;
            // The type-in ends in the frame the pointer moves on
            let out = draw(&mut ctx, at(90.0, UP, HOLD), &mut v);
            assert!(v > before, "slider {slider}: the drag's movement counts: {v}, was {before}");
            assert!(out.access.find(role, "").is_some_and(|n| n.id == id), "slider {slider}: the field's node is there");
            let focus = vec![InputEvent::Access(AccessRequest { target: id, action: AccessAction::Focus })];
            let out = draw(&mut ctx, with(focus, at(90.0, UP, HOLD)), &mut v);
            assert_eq!(out.access.focus, Some(id), "slider {slider}: a screen reader focuses it");
            draw(&mut ctx, at(90.0, UP, RELEASE), &mut v);
        }
    }

    /// A secondary press under the drag threshold when a value is typed in (2026-12-03): the
    /// pointer's movement while typing was added to the typed value the first frame the field
    /// was drawn again, even with the pointer still, while past the threshold before the typing
    /// it was dropped. Now it's dropped either way, and a press let go without passing the
    /// threshold is still a click (a context menu).
    #[test]
    fn a_secondary_press_under_the_threshold_when_typing_starts_leaves_the_typed_value() {
        let width = 200.0 - Context::new().theme.row_height - 2.0;
        // Ended by Enter or by Tab moving on to Next
        for slider in [false, true] {
            for tab in [false, true] {
                let mut ctx = Context::new();
                let mut v = 5.0;
                let clicked = std::cell::Cell::new(false);
                let draw = |ctx: &mut Context, input: UiInput, v: &mut f32| {
                    ctx.run(input, Rect::from_min_size(Vec2::ZERO, vec2(200.0, 200.0)), |ui| {
                        let r = if slider { ui.slider(v, 0.0..=100.0, "") } else { ui.drag_value(v, 1.0, None, "") };
                        clicked.set(clicked.get() | r.secondary_clicked);
                        ui.button("Next");
                    });
                };
                let with = |events: Vec<InputEvent>, input: UiInput| UiInput { events, ..input };
                draw(&mut ctx, with(vec![InputEvent::Key(Key::Tab)], at(50.0, UP, UP)), &mut v);
                draw(&mut ctx, at(50.0, UP, PRESS), &mut v);
                draw(&mut ctx, at(51.0, UP, HOLD), &mut v);
                assert_eq!(v, 5.0, "slider {slider} tab {tab}");
                draw(&mut ctx, with(vec![InputEvent::Key(Key::Enter)], at(51.0, UP, HOLD)), &mut v);
                draw(&mut ctx, UiInput { events: vec![InputEvent::Key(Key::A)], modifiers: crate::input::Modifiers::COMMAND, ..at(51.0, UP, HOLD) }, &mut v);
                draw(&mut ctx, with(vec![InputEvent::Text("50".into())], at(51.0, UP, HOLD)), &mut v);
                // The pointer moves while typing
                draw(&mut ctx, at(150.0, UP, HOLD), &mut v);
                let end = if tab { Key::Tab } else { Key::Enter };
                draw(&mut ctx, with(vec![InputEvent::Key(end)], at(150.0, UP, HOLD)), &mut v);
                draw(&mut ctx, at(150.0, UP, HOLD), &mut v);
                draw(&mut ctx, at(150.0, UP, HOLD), &mut v);
                assert_eq!(v, 50.0, "slider {slider} tab {tab}: the typed value holds with the pointer still");
                draw(&mut ctx, at(160.0, UP, HOLD), &mut v);
                let want = if slider { 50.0 + 10.0 * 100.0 / width * 0.1 } else { 51.0 };
                assert!((v - want).abs() < 0.006, "slider {slider} tab {tab}: moved 10 from the typed value: {v}, not {want}");
                draw(&mut ctx, at(160.0, UP, RELEASE), &mut v);
                assert!(!clicked.get(), "slider {slider} tab {tab}: a drag, not a click");
            }
        }
        // Under the threshold all through the typing, past it after: only the movement after
        // the typing counts, not the tremor and the movement while typing
        for slider in [false, true] {
            let mut ctx = Context::new();
            let mut v = 5.0;
            let draw = |ctx: &mut Context, input: UiInput, v: &mut f32| {
                frame(ctx, input, |ui| {
                    if slider { ui.slider(v, 0.0..=100.0, "") } else { ui.drag_value(v, 1.0, None, "") };
                });
            };
            let with = |events: Vec<InputEvent>, input: UiInput| UiInput { events, ..input };
            draw(&mut ctx, with(vec![InputEvent::Key(Key::Tab)], at(50.0, UP, UP)), &mut v);
            draw(&mut ctx, at(50.0, UP, PRESS), &mut v);
            draw(&mut ctx, at(51.0, UP, HOLD), &mut v);
            draw(&mut ctx, with(vec![InputEvent::Key(Key::Enter)], at(51.0, UP, HOLD)), &mut v);
            draw(&mut ctx, UiInput { events: vec![InputEvent::Key(Key::A)], modifiers: crate::input::Modifiers::COMMAND, ..at(51.0, UP, HOLD) }, &mut v);
            draw(&mut ctx, with(vec![InputEvent::Text("50".into())], at(51.0, UP, HOLD)), &mut v);
            draw(&mut ctx, at(53.0, UP, HOLD), &mut v);
            draw(&mut ctx, with(vec![InputEvent::Key(Key::Enter)], at(53.0, UP, HOLD)), &mut v);
            draw(&mut ctx, at(53.0, UP, HOLD), &mut v);
            assert_eq!(v, 50.0, "slider {slider}");
            draw(&mut ctx, at(63.0, UP, HOLD), &mut v);
            let want = if slider { 50.0 + 10.0 * 100.0 / width * 0.1 } else { 51.0 };
            assert!((v - want).abs() < 0.006, "slider {slider}: moved 10 after the typing: {v}, not {want}");
            draw(&mut ctx, at(63.0, UP, RELEASE), &mut v);
        }
        // Let go the frame the field is drawn again (Tab moved on): under the threshold all
        // along, a click; past it while typing, no click and the typed value
        for slider in [false, true] {
            for (to, click) in [(52.0, true), (150.0, false)] {
                let mut ctx = Context::new();
                let mut v = 5.0;
                let clicked = std::cell::Cell::new(false);
                let draw = |ctx: &mut Context, input: UiInput, v: &mut f32| {
                    ctx.run(input, Rect::from_min_size(Vec2::ZERO, vec2(200.0, 200.0)), |ui| {
                        let r = if slider { ui.slider(v, 0.0..=100.0, "") } else { ui.drag_value(v, 1.0, None, "") };
                        clicked.set(clicked.get() | r.secondary_clicked);
                        ui.button("Next");
                    });
                };
                let with = |events: Vec<InputEvent>, input: UiInput| UiInput { events, ..input };
                draw(&mut ctx, with(vec![InputEvent::Key(Key::Tab)], at(50.0, UP, UP)), &mut v);
                draw(&mut ctx, at(50.0, UP, PRESS), &mut v);
                draw(&mut ctx, at(51.0, UP, HOLD), &mut v);
                draw(&mut ctx, with(vec![InputEvent::Key(Key::Enter)], at(51.0, UP, HOLD)), &mut v);
                draw(&mut ctx, UiInput { events: vec![InputEvent::Key(Key::A)], modifiers: crate::input::Modifiers::COMMAND, ..at(51.0, UP, HOLD) }, &mut v);
                draw(&mut ctx, with(vec![InputEvent::Text("50".into())], at(51.0, UP, HOLD)), &mut v);
                draw(&mut ctx, at(to, UP, HOLD), &mut v);
                draw(&mut ctx, with(vec![InputEvent::Key(Key::Tab)], at(to, UP, HOLD)), &mut v);
                assert!(!clicked.get(), "slider {slider} to {to}");
                draw(&mut ctx, at(to, UP, RELEASE), &mut v);
                assert_eq!(clicked.get(), click, "slider {slider} to {to}");
                assert_eq!(v, 50.0, "slider {slider} to {to}");
            }
        }
    }

    /// A drag value: by the move in the frame it's let go, with either button.
    #[test]
    fn a_drag_values_move_in_the_frame_the_button_is_let_go_counts() {
        let mut ctx = Context::new();
        let mut v = 0.0;
        frame(&mut ctx, at(50.0, PRESS, UP), |ui| {
            ui.drag_value(&mut v, 1.0, None, "");
        });
        frame(&mut ctx, at(80.0, RELEASE, UP), |ui| {
            ui.drag_value(&mut v, 1.0, None, "");
        });
        assert_eq!(v, 30.0);
        let mut v = 1.0;
        frame(&mut ctx, at(50.0, UP, PRESS), |ui| {
            ui.drag_value(&mut v, 0.1, None, "");
        });
        frame(&mut ctx, at(60.0, UP, RELEASE), |ui| {
            ui.drag_value(&mut v, 0.1, None, "");
        });
        assert!((v - 1.1).abs() < 1e-6, "{v}");
    }

    /// A right-click with a tremor (under the drag threshold) is a click, which opens a context
    /// menu, and leaves the value as it was. Past the threshold, it's a fine drag of the whole
    /// movement from where it was pressed.
    #[test]
    fn a_right_clicks_tremor_on_a_slider_or_drag_value_changes_nothing() {
        for slider in [true, false] {
            let mut ctx = Context::new();
            let mut v = 5.0;
            let mut clicked = false;
            let draw = |ctx: &mut Context, x: f32, b: ButtonState, v: &mut f32, clicked: &mut bool| {
                frame(ctx, at(x, UP, b), |ui| {
                    let r = if slider { ui.slider(v, 0.0..=10.0, "") } else { ui.drag_value(v, 0.1, None, "") };
                    *clicked |= r.secondary_clicked;
                });
            };
            draw(&mut ctx, 60.0, PRESS, &mut v, &mut clicked);
            draw(&mut ctx, 62.5, HOLD, &mut v, &mut clicked);
            draw(&mut ctx, 62.5, RELEASE, &mut v, &mut clicked);
            assert_eq!(v, 5.0, "slider {slider}");
            assert!(clicked, "slider {slider}");
            // Past the threshold: the whole move, the tremor before it too
            let mut clicked = false;
            draw(&mut ctx, 60.0, PRESS, &mut v, &mut clicked);
            draw(&mut ctx, 62.5, HOLD, &mut v, &mut clicked);
            assert_eq!(v, 5.0, "slider {slider}");
            draw(&mut ctx, 70.0, HOLD, &mut v, &mut clicked);
            draw(&mut ctx, 70.0, RELEASE, &mut v, &mut clicked);
            assert!(!clicked, "slider {slider}");
            if slider {
                let width = 200.0 - ctx.theme.row_height - 2.0;
                let want = 5.0 + 10.0 * 10.0 / width * 0.1;
                assert!((v - want).abs() < 0.002, "{v} {want}");
            } else {
                assert!((v - 5.1).abs() < 1e-5, "{v}");
            }
        }
    }

    #[test]
    fn a_slider_over_a_range_wider_than_f32_holds_moves_to_finite_values() {
        let (lo, hi) = (-f32::MAX, f32::MAX);
        let mut ctx = Context::new();
        // A secondary press with no movement keeps the value
        let mut s = 5.0;
        frame(&mut ctx, at(20.0, UP, PRESS), |ui| {
            ui.slider(&mut s, lo..=hi, "");
        });
        frame(&mut ctx, at(20.0, UP, HOLD), |ui| {
            ui.slider(&mut s, lo..=hi, "");
        });
        assert_eq!(s, 5.0, "not the minimum");
        frame(&mut ctx, at(20.0, UP, RELEASE), |ui| {
            ui.slider(&mut s, lo..=hi, "");
        });
        // A click halfway along is about the middle, at the start the minimum
        let width = 200.0 - ctx.theme.row_height - 2.0;
        frame(&mut ctx, at(width * 0.5, PRESS, UP), |ui| {
            ui.slider(&mut s, lo..=hi, "");
        });
        assert!(s.is_finite() && s.abs() < hi * 0.01, "{s}");
        frame(&mut ctx, at(width * 0.5, RELEASE, UP), |ui| {
            ui.slider(&mut s, lo..=hi, "");
        });
        frame(&mut ctx, at(0.0, PRESS, UP), |ui| {
            ui.slider(&mut s, lo..=hi, "");
        });
        assert_eq!(s, lo);
        // A step from the keyboard (a screen reader's) is a hundredth of the range, not all of it
        let mut h = crate::harness::Harness::new_state(|ui, v: &mut f32| {
            ui.slider(v, -f32::MAX..=f32::MAX, "Wide");
        }, 0.0f32);
        h.request(crate::access::Role::Slider, "Wide", crate::access::AccessAction::Increment);
        let v = *h.state();
        assert!(v > 0.0 && v < f32::MAX * 0.1, "{v}");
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
        // (Text with no key of its own and a key, given together: the key has the next frame)
        typed(&mut ctx, &mut v, vec![InputEvent::Text("12".into()), InputEvent::Key(Key::Enter)]);
        typed(&mut ctx, &mut v, vec![]);
        assert_eq!(v, 5.0);
    }

    #[test]
    fn a_focused_value_is_not_rounded_while_idle_or_disabled() {
        let mut h = crate::harness::Harness::new_state(
            |ui, s: &mut (f32, bool)| {
                let (v, on) = (&mut s.0, s.1);
                ui.add_enabled(on, |ui| ui.drag_value(v, 1.0, None, "Amount"));
            },
            (0.123, true),
        );
        h.focus(crate::access::Role::SpinButton, "Amount");
        h.steps(3);
        assert_eq!(h.state().0, 0.123, "unchanged while idle");
        h.state_mut().1 = false;
        h.press(Key::Up);
        assert_eq!(h.state().0, 0.123, "unchanged while disabled");
        // (Drawn disabled, it gave up focus: focused again once it's enabled)
        h.state_mut().1 = true;
        h.step();
        h.focus(crate::access::Role::SpinButton, "Amount");
        h.press(Key::Up);
        assert_eq!(h.state().0, 10.0, "a step rounds it");
    }

    #[test]
    fn home_and_end_reach_the_ends_and_steps_stay_in_the_range() {
        let mut h = crate::harness::Harness::new_state(
            |ui, v: &mut f32| {
                ui.drag_value(v, 0.1, Some(0.05..=0.95), "Mix");
            },
            0.5,
        );
        h.focus(crate::access::Role::SpinButton, "Mix");
        h.press(Key::End);
        assert_eq!(*h.state(), 0.95);
        h.press(Key::Home);
        assert_eq!(*h.state(), 0.05);
        h.press(Key::PageUp);
        h.press(Key::PageUp);
        assert_eq!(*h.state(), 0.95, "a step past the end stops at it");
        h.press(Key::PageDown).press(Key::PageDown);
        assert_eq!(*h.state(), 0.05);
    }

    #[test]
    fn enter_after_a_step_types_in_the_stepped_value() {
        use crate::access::Role;
        use crate::input::Modifiers;
        let mut h = crate::harness::Harness::new_state(
            |ui, s: &mut (f32, f32)| {
                ui.drag_value(&mut s.0, 1.0, None, "Amount");
                ui.slider(&mut s.1, 0.0..=1.0, "Mix");
            },
            (5.0, 0.5),
        );
        h.focus(Role::SpinButton, "Amount");
        // (A frame takes every key it's given, not one: the widget's own order)
        h.ctx().whole_input = true;
        h.events(vec![InputEvent::Key(Key::Up), InputEvent::Key(Key::Enter)], Modifiers::NONE);
        assert_eq!(h.state().0, 15.0);
        assert_eq!(h.focused().map(|n| n.role), Some(Role::TextInput), "Enter typed a value in");
        h.step();
        h.press(Key::Enter);
        assert_eq!(h.state().0, 15.0, "entered as it was shown, not as it was before the step");
        h.focus(Role::Slider, "Mix");
        h.events(vec![InputEvent::Key(Key::Right), InputEvent::Key(Key::Enter)], Modifiers::NONE);
        assert!((h.state().1 - 0.51).abs() < 1e-6, "{}", h.state().1);
        h.step();
        h.press(Key::Enter);
        assert!((h.state().1 - 0.51).abs() < 1e-6, "{}", h.state().1);
    }

    #[test]
    fn a_typed_value_entered_before_an_escape_is_kept() {
        use crate::access::Role;
        use crate::input::Modifiers;
        let mut h = crate::harness::Harness::new_state(
            |ui, v: &mut f32| {
                ui.drag_value(v, 1.0, None, "Amount");
            },
            5.0,
        );
        h.focus(Role::SpinButton, "Amount");
        h.press(Key::Enter);
        h.step();
        // (A frame takes every key it's given, not one: the widget's own order)
        h.ctx().whole_input = true;
        h.events(vec![InputEvent::Text("7".into()), InputEvent::Key(Key::Enter), InputEvent::Key(Key::Escape)], Modifiers::NONE);
        assert_eq!(*h.state(), 7.0, "Enter came first");
        // Escape first keeps the old value, whatever comes after
        h.focus(Role::SpinButton, "Amount");
        h.press(Key::Enter);
        h.step();
        h.events(vec![InputEvent::Text("9".into()), InputEvent::Key(Key::Escape), InputEvent::Key(Key::Enter), InputEvent::Text("8".into())], Modifiers::NONE);
        assert_eq!(*h.state(), 7.0);
    }

    #[test]
    fn escape_that_cancels_typing_a_value_leaves_its_dialog_open() {
        use crate::access::Role;
        let mut h = crate::harness::Harness::new_state(
            |ui, (v, open): &mut (f32, bool)| {
                ui.dialog(open, "Settings", |ui| {
                    ui.drag_value(v, 1.0, None, "Amount");
                });
            },
            (5.0, true),
        );
        h.step();
        h.focus(Role::SpinButton, "Amount");
        h.press(Key::Enter);
        h.step();
        h.events(vec![InputEvent::Text("9".into()), InputEvent::Key(Key::Escape)], crate::input::Modifiers::NONE);
        h.step();
        assert_eq!(*h.state(), (5.0, true), "the typing is cancelled and the dialog stays open");
        // A second Escape, with nothing being typed, closes the dialog
        h.press(Key::Escape);
        h.step();
        assert!(!h.state().1);
    }

    #[test]
    fn a_typed_value_left_by_tab_is_entered_and_the_escape_after_goes_on_to_the_dialog() {
        use crate::access::Role;
        let mut h = crate::harness::Harness::new_state(
            |ui, (v, open, name): &mut (f32, bool, String)| {
                ui.dialog(open, "Settings", |ui| {
                    ui.drag_value(v, 1.0, None, "Amount");
                    ui.text_edit(name, "Name");
                });
            },
            (5.0, true, String::from("n")),
        );
        h.step();
        h.focus(Role::SpinButton, "Amount");
        h.press(Key::Enter);
        h.step();
        // Given together, as one key per frame: the Tab enters the value, the Escape is the dialog's
        h.events(
            vec![InputEvent::Text("9".into()), InputEvent::Key(Key::Tab), InputEvent::Key(Key::Escape)],
            crate::input::Modifiers::NONE,
        );
        h.step();
        assert_eq!((h.state().0, h.state().1), (9.0, false));
    }

    #[test]
    fn a_slider_dragged_to_its_start_stays_in_its_range() {
        let mut ctx = Context::new();
        let mut v = 0.5;
        frame(&mut ctx, at(0.0, PRESS, UP), |ui| {
            ui.slider(&mut v, 0.0004..=1.0, "");
        });
        assert!(v >= 0.0004, "{v}");
    }

    #[test]
    fn a_screen_reader_cannot_set_a_value_that_is_not_a_number() {
        use crate::access::{AccessAction, Role};
        let mut h = crate::harness::Harness::new_state(
            |ui, s: &mut (f32, f32)| {
                ui.drag_value(&mut s.0, 1.0, None, "Amount");
                ui.slider(&mut s.1, 0.0..=1.0, "Mix");
            },
            (5.0, 0.5),
        );
        for a in [AccessAction::SetNumber(f64::NAN), AccessAction::SetNumber(1e300), AccessAction::SetNumber(f64::INFINITY), AccessAction::SetValue("inf".into()), AccessAction::SetValue("NaN".into())] {
            h.request(Role::SpinButton, "Amount", a.clone());
            assert_eq!(h.state().0, 5.0, "{a:?} leaves it");
            h.request(Role::Slider, "Mix", a.clone());
            assert!(h.state().1.is_finite(), "{a:?} leaves the slider a number");
        }
        assert_eq!(h.state().1, 0.5, "and its value");
        h.request(Role::SpinButton, "Amount", AccessAction::SetNumber(7.0));
        assert_eq!(h.state().0, 7.0, "a number is set");
    }

    #[test]
    fn clamp_to_takes_its_ends_either_way_round_and_passes_over_a_nan_end() {
        use super::clamp_to;
        assert_eq!(clamp_to(7.0, 0.0, 5.0), 5.0);
        assert_eq!(clamp_to(7.0, 5.0, 0.0), 5.0, "reversed");
        assert_eq!(clamp_to(-1.0, 5.0, 0.0), 0.0);
        assert_eq!(clamp_to(7.0, f32::NAN, 5.0), 5.0, "a NaN start doesn't hold it");
        assert_eq!(clamp_to(7.0, 0.0, f32::NAN), 0.0, "a NaN end: only the start does");
        assert_eq!(clamp_to(7.0, f32::NAN, f32::NAN), 7.0, "no ends");
        assert_eq!(clamp_to(7.0, f32::INFINITY, f32::NEG_INFINITY), 7.0, "a range from no data");
    }

    #[test]
    fn a_drag_value_with_a_reversed_or_nan_range_is_dragged_typed_and_stepped_without_a_panic() {
        use crate::access::Role;
        for range in [5.0..=0.0, f32::INFINITY..=f32::NEG_INFINITY, 0.0..=f32::NAN, f32::NAN..=f32::NAN] {
            let r2 = range.clone();
            let mut h = crate::harness::Harness::new_state(move |ui, v: &mut f32| {
                ui.drag_value(v, 1.0, Some(r2.clone()), "V");
            }, 1.0);
            let rect = h.get(Role::SpinButton, "V").rect;
            h.drag_at(rect.min + vec2(10.0, 5.0), rect.min + vec2(40.0, 5.0), 3);
            h.focus(Role::SpinButton, "V");
            h.press(Key::Up).press(Key::End).press(Key::Home);
            h.press(Key::Enter);
            h.step();
            h.type_text("3\n");
            assert!(h.state().is_finite(), "{range:?}: {}", h.state());
        }
        // A slider over a range with no ends (from no data) too
        let mut h = crate::harness::Harness::new_state(|ui, v: &mut f32| {
            ui.slider(v, f32::NAN..=f32::NAN, "S");
        }, 1.0);
        let rect = h.get(Role::Slider, "S").rect;
        h.drag_at(rect.min + vec2(10.0, 5.0), rect.min + vec2(40.0, 5.0), 3);
        h.focus(Role::Slider, "S");
        h.press(Key::Right);
    }

    #[test]
    fn a_value_being_typed_into_is_dropped_when_its_field_is_hidden() {
        use crate::access::Role;
        let mut h = crate::harness::Harness::new_state(
            |ui, s: &mut (f32, bool)| {
                if s.1 {
                    ui.drag_value(&mut s.0, 1.0, None, "Amount");
                }
                ui.button("Elsewhere");
            },
            (5.0, true),
        );
        h.focus(Role::SpinButton, "Amount");
        h.press(Key::Enter);
        h.step();
        h.type_text("9");
        h.state_mut().1 = false;
        h.steps(3);
        assert_eq!(h.state().0, 5.0);
        h.state_mut().1 = true;
        h.steps(2);
        assert_eq!(h.state().0, 5.0, "what was typed isn't entered when it's shown again");
        assert!(h.query(Role::SpinButton, "Amount").is_some(), "shown as a value, not being typed into");
    }

    #[test]
    fn a_drag_value_whose_speed_is_not_a_number_drags_to_a_number() {
        use crate::access::Role;
        for speed in [f32::NAN, f32::INFINITY, 0.0, -1.0] {
            let mut h = crate::harness::Harness::new_state(move |ui, v: &mut f32| {
                ui.drag_value(v, speed, None, "V");
            }, 1.0);
            h.drag(Role::SpinButton, "V", vec2(30.0, 0.0));
            assert!(h.state().is_finite() && *h.state() != 1.0, "{speed}: {}", h.state());
            h.focus(Role::SpinButton, "V");
            h.press(Key::Up);
            assert!(h.state().is_finite(), "{speed}: {}", h.state());
        }
        // A slider over a range with an end that isn't a number is dragged to a number
        for range in [f32::NAN..=f32::NAN, 0.0..=f32::INFINITY, f32::NEG_INFINITY..=f32::NAN] {
            let r2 = range.clone();
            let mut h = crate::harness::Harness::new_state(move |ui, v: &mut f32| {
                ui.slider(v, r2.clone(), "S");
            }, 0.0);
            h.drag(Role::Slider, "S", vec2(30.0, 0.0));
            assert!(h.state().is_finite(), "{range:?}: {}", h.state());
        }
    }

    #[test]
    fn a_row_whose_width_is_not_a_number_draws_its_value_fields_without_a_panic() {
        let mut h = crate::harness::Harness::new_state(|ui, v: &mut f32| {
            let mut child = ui.child_ui(Rect::from_min_size(vec2(0.0, 0.0), vec2(100.0, 100.0)), crate::ui::Direction::Vertical);
            // (Past what the layout lets in: a row made NaN wide by hand)
            child.layout.cursor.x = f32::NAN;
            child.slider(v, 0.0..=1.0, "Level");
            child.layout.max_rect.max.x = f32::INFINITY;
            child.layout.cursor.x = f32::NEG_INFINITY;
            child.drag_value(v, 1.0, None, "Amount");
        }, 0.5);
        h.step();
    }

    #[test]
    fn typing_a_value_ended_from_the_keyboard_gives_focus_back_to_its_field() {
        use crate::access::Role;
        let mut h = crate::harness::Harness::new_state(
            |ui, v: &mut f32| {
                ui.button("Before");
                ui.drag_value(v, 1.0, None, "Amount");
                ui.button("After");
            },
            5.0,
        );
        for (end, want) in [(Key::Enter, 7.0), (Key::Escape, 7.0)] {
            let field = h.get(Role::SpinButton, "Amount").id;
            h.ctx().request_focus_visible(field);
            h.step();
            h.press(Key::Enter);
            assert_eq!(h.focused().map(|n| n.role), Some(Role::TextInput));
            h.events(vec![InputEvent::Text("7".into()), InputEvent::Key(end)], crate::input::Modifiers::NONE);
            h.step();
            assert_eq!(*h.state(), want);
            let f = h.focused();
            assert_eq!(f.as_ref().map(|n| (n.role, n.label.as_str())), Some((Role::SpinButton, "Amount")), "{end:?}");
            assert!(h.ctx().focus_visible(), "its ring shown");
            h.press(Key::Tab);
            assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("After"), "Tab goes on from it");
        }
    }

    #[test]
    fn a_new_type_in_has_nothing_to_undo_from_the_last() {
        use crate::access::Role;
        use crate::input::Modifiers;
        let mut h = crate::harness::Harness::new_state(
            |ui, v: &mut f32| {
                ui.drag_value(v, 1.0, None, "Amount");
            },
            5.0,
        );
        h.step();
        h.focus(Role::SpinButton, "Amount");
        h.press(Key::Enter);
        h.step();
        h.type_text("12");
        h.press(Key::Enter);
        assert_eq!(*h.state(), 12.0);
        h.steps(3);
        // Started with Enter: Ctrl+Z doesn't bring back what the last one typed
        h.press(Key::Enter);
        h.step();
        h.shortcut(Modifiers::COMMAND, Key::Z);
        assert_eq!(h.get(Role::TextInput, "").value.as_deref(), Some("12"));
        h.press(Key::Enter);
        assert_eq!(*h.state(), 12.0);
        h.steps(3);
        // Started with the type-in button at the field's right end, the same
        h.press(Key::Enter);
        h.step();
        h.type_text("34");
        h.press(Key::Enter);
        assert_eq!(*h.state(), 34.0);
        h.steps(3);
        let field = h.get(Role::SpinButton, "Amount").rect;
        h.click_at(vec2(field.max.x + 2.0 + field.height() * 0.5, field.center().y));
        h.step();
        assert_eq!(h.focused().map(|n| n.role), Some(Role::TextInput), "the button typed a value in");
        h.shortcut(Modifiers::COMMAND, Key::Z);
        assert_eq!(h.get(Role::TextInput, "").value.as_deref(), Some("34"));
        h.press(Key::Enter);
        assert_eq!(*h.state(), 34.0);
    }
}

