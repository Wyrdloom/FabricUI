//! Groups, panels, collapsing sections, tree rows, scroll areas and tabs.

use crate::context::{CursorIcon, Id};
use crate::geom::{Rect, Vec2, vec2};
use crate::ui::{Direction, Response, Sense, Ui};
use std::hash::Hash;

/// What `collapsing` returns: the header's response, and the body's result when open.
pub struct CollapsingResponse<R> {
    pub header: Response,
    pub body: Option<R>,
    pub open: bool,
}

#[derive(Default, Clone, Copy)]
struct OpenState {
    known: bool,
    open: bool,
}

impl crate::context::Context {
    /// Every collapsing section's and tree row's open state as the user left it (by id), for
    /// an app to keep between runs (see `restore_open_sections`).
    pub fn open_sections(&self) -> Vec<(u64, bool)> {
        let mut out: Vec<(u64, bool)> = self.memory.data.iter().filter_map(|(id, d)| d.downcast_ref::<OpenState>().filter(|s| s.known).map(|s| (id.0, s.open))).collect();
        out.sort_unstable();
        out
    }

    /// Opens or shuts sections as `open_sections` gave them (ids are the same from run to run:
    /// made from the sections' titles or ids).
    pub fn restore_open_sections(&mut self, sections: &[(u64, bool)]) {
        for &(id, open) in sections {
            *self.state::<OpenState>(Id(id)) = OpenState { known: true, open };
        }
    }
}

#[derive(Default, Clone, Copy)]
struct ScrollState {
    offset: f32,
    content_height: f32,
    drag_start_offset: f32,
}

impl Ui<'_> {
    /// Content in a padded, rounded frame across the available width.
    pub fn group<R>(&mut self, f: impl FnOnce(&mut Ui) -> R) -> R {
        let (pad, radius, bg) = (self.theme().group_padding, self.theme().radius, self.theme().group_bg);
        self.framed(pad, radius, bg, None, f)
    }

    /// A frame of colour `bg` round what `f` places (padded by `pad`), across the available
    /// width, and the frame's rect (to drag it by, say).
    pub fn frame<R>(&mut self, bg: crate::geom::Color, pad: f32, f: impl FnOnce(&mut Ui) -> R) -> (R, Rect) {
        let radius = self.theme().radius;
        let start = self.cursor();
        let w = self.available_width();
        let bg_slot = self.ctx.painter.placeholder(self.layer, self.clip);
        let inner = Rect::from_min_max(vec2(start.x + pad, start.y + pad), vec2(start.x + w - pad, start.y + pad + 1e5));
        let (r, used) = {
            let mut child = self.child_ui(inner, Direction::Vertical);
            let r = f(&mut child);
            (r, child.used_rect())
        };
        let bottom = if used.height() > 0.0 { used.max.y } else { start.y + pad } + pad;
        let frame = Rect::from_min_max(start, vec2(start.x + w, bottom));
        self.ctx.painter.fill_placeholder(self.layer, bg_slot, frame, bg, radius);
        self.allocate(frame.size());
        (r, frame)
    }

    /// A card with a title bar, across the available width.
    pub fn panel<R>(&mut self, title: &str, f: impl FnOnce(&mut Ui) -> R) -> R {
        let (pad, radius, bg) = (self.theme().group_padding, self.theme().radius, self.theme().group_bg);
        self.framed(pad, radius, bg, Some(title), f)
    }

    fn framed<R>(&mut self, pad: f32, radius: f32, bg: crate::geom::Color, title: Option<&str>, f: impl FnOnce(&mut Ui) -> R) -> R {
        let theme = self.theme().clone();
        // (Flowing into columns: placed in its column)
        self.flow_place();
        let start = self.cursor();
        let w = self.available_width();
        let bg_slot = self.ctx.painter.placeholder(self.layer, self.clip);
        let mut top = start.y + pad;
        if let Some(t) = title {
            let h = theme.row_height + 4.0;
            let bar = Rect::from_min_size(start, vec2(w, h));
            self.paint_rect(bar, theme.header_bg, radius);
            let g = self.layout_text(t, theme.text_size, None);
            self.paint_galley(vec2(bar.min.x + pad, bar.center().y - g.size.y * 0.5), &g, theme.strong_text);
            top = start.y + h + pad;
        }
        let inner = Rect::from_min_max(vec2(start.x + pad, top), vec2(start.x + w - pad, top + 1e5));
        let (r, used) = {
            let mut child = self.child_ui(inner, Direction::Vertical);
            let r = f(&mut child);
            (r, child.used_rect())
        };
        let bottom = if used.height() > 0.0 { used.max.y } else { top } + pad;
        let frame = Rect::from_min_max(start, vec2(start.x + w, bottom));
        self.ctx.painter.fill_placeholder(self.layer, bg_slot, frame, bg, radius);
        self.allocate(frame.size());
        self.flow_placed(start.y);
        r
    }

    fn open_state(&mut self, id: Id, default_open: bool) -> bool {
        let st = self.ctx.state::<OpenState>(id);
        if !st.known {
            *st = OpenState { known: true, open: default_open };
        }
        st.open
    }

    /// A clickable header that shows or hides its body. The open state is remembered under
    /// `title` (use `push_id` for repeated titles).
    pub fn collapsing<R>(&mut self, title: &str, default_open: bool, f: impl FnOnce(&mut Ui) -> R) -> CollapsingResponse<R> {
        self.collapsing_with_id(title, title, default_open, f)
    }

    /// `collapsing`, its open state remembered under `id_source` rather than its title (a title
    /// that changes, a count in it, say, keeps it open or shut).
    pub fn collapsing_with_id<R>(&mut self, id_source: impl Hash, title: &str, default_open: bool, f: impl FnOnce(&mut Ui) -> R) -> CollapsingResponse<R> {
        let theme = self.theme().clone();
        let id = self.make_id(("collapsing", id_source));
        let mut open = self.open_state(id, default_open);
        let row = self.allocate(vec2(f32::INFINITY, theme.row_height));
        let header = self.interact(row, id, Sense::CLICK);
        if header.clicked {
            open = !open;
            self.ctx.state::<OpenState>(id).open = open;
        }
        if header.hovered {
            self.paint_rect(row, theme.header_bg, theme.radius);
            self.set_cursor_icon(CursorIcon::PointingHand);
        }
        let a = theme.text_size * 0.5;
        let arrow = Rect::from_min_size(vec2(row.min.x + 4.0, row.center().y - a * 0.5), vec2(a, a));
        self.ctx.painter.triangle(self.layer, self.clip, arrow, theme.weak_text, open);
        let g = self.layout_text(title, theme.text_size, None);
        self.paint_galley(vec2(arrow.max.x + 8.0, row.center().y - g.size.y * 0.5), &g, theme.strong_text);
        let body = if open { Some(self.indent(f)) } else { None };
        CollapsingResponse { header, body, open }
    }

    /// One row of a tree: an arrow to open its children (when `has_children`) and a label that
    /// is drawn selected when `selected`. The returned response is the label's: act on
    /// `clicked()` to select. Children are drawn by `children`, indented, while open.
    pub fn tree_node(&mut self, id_source: impl Hash, label: &str, selected: bool, has_children: bool, default_open: bool, children: impl FnOnce(&mut Ui)) -> Response {
        let theme = self.theme().clone();
        let id = self.make_id(("tree", id_source));
        let mut open = self.open_state(id, default_open);
        let h = theme.row_height - 2.0;
        let row = self.allocate(vec2(f32::INFINITY, h));
        let arrow_w = h * 0.8;
        let arrow_rect = Rect::from_min_size(row.min, vec2(arrow_w, h));
        let label_rect = Rect::from_min_max(vec2(row.min.x + arrow_w, row.min.y), row.max);
        if has_children {
            let ar = self.interact(arrow_rect, id.with("arrow"), Sense::CLICK);
            if ar.clicked {
                open = !open;
                self.ctx.state::<OpenState>(id).open = open;
            }
            let a = theme.text_size * 0.45;
            let tri = Rect::from_min_size(arrow_rect.center() - vec2(a, a) * 0.5, vec2(a, a));
            let c = if ar.hovered { theme.strong_text } else { theme.weak_text };
            self.ctx.painter.triangle(self.layer, self.clip, tri, c, open);
        }
        let r = self.interact(label_rect, id, Sense::CLICK);
        let bg = if selected {
            theme.button_on.idle.bg
        } else if r.hovered {
            theme.header_bg
        } else {
            crate::geom::Color::TRANSPARENT
        };
        self.paint_rect(label_rect, bg, theme.radius);
        let g = self.layout_text(label, theme.text_size, None);
        let color = if selected { theme.button_on.idle.text } else { theme.text };
        let saved = self.clip;
        self.clip = self.clip.intersect(&label_rect);
        self.paint_galley(vec2(label_rect.min.x + 4.0, label_rect.center().y - g.size.y * 0.5), &g, color);
        self.clip = saved;
        if has_children && open {
            self.push_id(id, |ui| ui.indent(children));
        }
        r
    }

    /// A region `height` points tall (`f32::INFINITY` = down to the bottom of this UI) whose
    /// content scrolls with the wheel or by dragging the scrollbar. The offset is remembered
    /// under `id_source`.
    pub fn scroll_area<R>(&mut self, id_source: impl Hash, height: f32, f: impl FnOnce(&mut Ui) -> R) -> R {
        let theme = self.theme().clone();
        let id = self.make_id(("scroll", id_source));
        let start = self.cursor();
        let w = self.available_width();
        let h = if height.is_infinite() { (self.max_rect().max.y - start.y).max(0.0) } else { height };
        let view = Rect::from_min_size(start, vec2(w, h));
        let mut st = *self.ctx.state::<ScrollState>(id);
        let bar_w = theme.scrollbar_width;
        let content_rect = Rect::from_min_max(vec2(view.min.x, view.min.y - st.offset), vec2(view.max.x - bar_w - 2.0, view.min.y - st.offset + 1e6));
        let (r, used) = {
            let clip = self.clip.intersect(&view);
            let mut child = self.child_ui(content_rect, Direction::Vertical);
            child.clip = clip;
            let r = f(&mut child);
            (r, child.used_rect())
        };
        st.content_height = if used.height() > 0.0 { used.max.y - content_rect.min.y } else { 0.0 };
        let max_offset = (st.content_height - h).max(0.0);
        // The wheel scrolls the innermost area under the pointer
        let over = self.ctx.input.pointer.is_some_and(|p| view.contains(p) && self.clip.contains(p));
        if over && self.ctx.input.wheel.y != 0.0 && max_offset > 0.0 {
            st.offset -= self.ctx.input.wheel.y;
            self.ctx.input.wheel.y = 0.0;
        }
        // Scrollbar
        if max_offset > 0.0 {
            let track = Rect::from_min_max(vec2(view.max.x - bar_w, view.min.y), view.max);
            let thumb_h = thumb_height(h, st.content_height);
            let thumb_y = track.min.y + (h - thumb_h) * (st.offset / max_offset).clamp(0.0, 1.0);
            let thumb = Rect::from_min_size(vec2(track.min.x, thumb_y), vec2(bar_w, thumb_h));
            let tr = self.interact(track, id.with("bar"), Sense::DRAG);
            if tr.pressed {
                st.drag_start_offset = st.offset;
                if !thumb.contains(self.ctx.input.pointer.unwrap_or_default()) {
                    // Jump so the thumb centres on the pointer
                    let p = self.ctx.input.pointer.unwrap_or_default().y;
                    st.offset = ((p - track.min.y - thumb_h * 0.5) / (h - thumb_h).max(1.0)) * max_offset;
                    st.drag_start_offset = st.offset;
                }
            }
            if tr.is_pointer_down {
                let dy = self.ctx.input.pointer.unwrap_or_default().y - self.ctx.memory.drag_origin.y;
                st.offset = st.drag_start_offset + dy * st.content_height / h;
            }
            let c = if tr.hovered || tr.is_pointer_down { theme.scrollbar_hovered } else { theme.scrollbar };
            self.paint_rect(thumb, c, bar_w * 0.5);
        }
        st.offset = st.offset.clamp(0.0, max_offset);
        *self.ctx.state::<ScrollState>(id) = st;
        self.allocate(vec2(w, h));
        r
    }

    /// A row of tabs; sets `selected` when one is clicked.
    pub fn tabs(&mut self, selected: &mut usize, names: &[&str]) -> Response {
        let theme = self.theme().clone();
        let mut out: Option<Response> = None;
        let start = self.cursor();
        self.horizontal_wrapped(|ui| {
            for (i, n) in names.iter().enumerate() {
                let on = *selected == i;
                let style = if on { theme.button_on } else { theme.button };
                let mut r = ui.button_with(n, &style, None);
                if r.clicked && !on {
                    *selected = i;
                    r.changed = true;
                }
                out = Some(match out {
                    Some(p) => p.union(r),
                    None => r,
                });
            }
        });
        let _ = start;
        out.unwrap_or_default()
    }

    /// Height left below the cursor.
    pub fn available_height(&self) -> f32 {
        (self.max_rect().max.y - self.cursor().y).max(0.0)
    }

    /// Reserves `size` (useful for custom drawing); returns its rect and response.
    pub fn allocate_response(&mut self, size: Vec2, sense: Sense) -> Response {
        let rect = self.allocate(size);
        let id = self.next_id();
        self.interact(rect, id, sense)
    }
}

#[cfg(test)]
mod tests {
    use crate::context::Context;
    use crate::geom::{Rect, Vec2, vec2};
    use crate::input::{ButtonState, UiInput};

    #[test]
    fn open_sections_are_kept_and_restored() {
        let mut ctx = Context::default();
        let rect = Rect::from_min_size(Vec2::ZERO, vec2(400.0, 400.0));
        let open = |ctx: &mut Context| {
            let mut was = false;
            ctx.run(UiInput::default(), rect, |ui| {
                was = ui.collapsing("Filters", false, |_| ()).open;
            });
            was
        };
        assert!(!open(&mut ctx));
        let id = ctx.open_sections()[0].0;
        let mut next = Context::default();
        next.restore_open_sections(&[(id, true)]);
        assert!(open(&mut next), "opened as kept");
        assert_eq!(next.open_sections(), vec![(id, true)]);
    }

    /// Panels in a flow go into as many columns as fit, in order (down, then across), the
    /// columns about as tall as each other; narrower than two columns, one under another. What
    /// comes after the flow goes under its tallest column.
    #[test]
    fn panels_flow_into_balanced_columns_in_order() {
        let mut ctx = Context::new();
        let rows = [10usize, 2, 10, 2, 6, 3];
        let run = |ctx: &mut Context, width: f32| {
            let rect = Rect::from_min_size(Vec2::ZERO, vec2(width, 4000.0));
            let mut placed: Vec<Rect> = Vec::new();
            let after;
            ctx.begin_frame(UiInput::default());
            {
                let mut ui = ctx.ui(rect, "t");
                ui.flow("tool", 300.0, |ui| {
                    for (k, n) in rows.iter().enumerate() {
                        ui.panel(&format!("Panel {k}"), |ui| {
                            let top = ui.cursor();
                            for i in 0..*n {
                                ui.label(&format!("row {i}"));
                            }
                            placed.push(Rect::from_min_max(top, vec2(top.x + ui.available_width(), ui.cursor().y)));
                        });
                    }
                });
                after = ui.cursor().y;
            }
            ctx.end_frame();
            (placed, after)
        };
        // (The first frame learns the panels' heights)
        run(&mut ctx, 1000.0);
        let (placed, after) = run(&mut ctx, 1000.0);
        let xs: Vec<f32> = placed.iter().map(|r| r.min.x).collect();
        assert!(xs.windows(2).all(|w| w[1] >= w[0]), "in order, down then across: {xs:?}");
        let mut cols: Vec<f32> = xs.clone();
        cols.dedup();
        assert_eq!(cols.len(), 3, "three columns fit 1000 at 300 or more: {xs:?}");
        // A tall panel among short ones doesn't leave columns empty
        let mut tall = Context::new();
        let heights = [2usize, 2, 30, 2, 2, 2];
        let mut xs: Vec<f32> = Vec::new();
        for _ in 0..2 {
            xs.clear();
            tall.begin_frame(UiInput::default());
            {
                let mut ui = tall.ui(Rect::from_min_size(Vec2::ZERO, vec2(1600.0, 4000.0)), "t");
                ui.flow("tall", 300.0, |ui| {
                    for (k, n) in heights.iter().enumerate() {
                        ui.panel(&format!("P{k}"), |ui| {
                            xs.push(ui.cursor().x);
                            for i in 0..*n {
                                ui.label(&format!("row {i}"));
                            }
                        });
                    }
                });
            }
            tall.end_frame();
        }
        let mut used = xs.clone();
        used.dedup();
        assert_eq!(used.len(), 5, "every column used: {xs:?}");
        // One panel, placed wide: a column no wider than twice the least
        let mut one = Context::new();
        for _ in 0..2 {
            one.begin_frame(UiInput::default());
            let mut width = 0.0;
            {
                let mut ui = one.ui(Rect::from_min_size(Vec2::ZERO, vec2(2000.0, 400.0)), "t");
                ui.flow("one", 300.0, |ui| ui.panel("Only", |ui| width = ui.available_width()));
            }
            one.end_frame();
            assert!(width <= 600.0, "{width}");
        }
        assert!(placed.iter().all(|r| r.width() < 340.0), "each a column wide");
        // Within a column, one under another
        for w in placed.windows(2) {
            if w[0].min.x == w[1].min.x {
                assert!(w[1].min.y > w[0].max.y, "{placed:?}");
            }
        }
        // Balanced: no column as tall as them all one under another
        let bottoms: Vec<f32> = cols.iter().map(|x| placed.iter().filter(|r| r.min.x == *x).map(|r| r.max.y).fold(0.0, f32::max)).collect();
        let (single, after_single) = {
            let mut c = Context::new();
            run(&mut c, 500.0);
            run(&mut c, 500.0)
        };
        assert!(single.iter().all(|r| r.min.x == single[0].min.x), "narrower than two columns: one under another");
        assert!(bottoms.iter().copied().fold(0.0, f32::max) < after_single * 0.6, "{bottoms:?} against {after_single}");
        assert!(after >= bottoms.iter().copied().fold(0.0, f32::max), "after the flow, under its tallest column");
    }

    /// A panel's labelled rows give their labels the room the longest needs, 40% to 60% of the
    /// row, all the same (the fields lined up).
    #[test]
    fn labels_get_the_room_the_longest_needs() {
        let mut ctx = Context::new();
        let mut fields: Vec<f32> = Vec::new();
        for _ in 0..3 {
            fields.clear();
            ctx.begin_frame(UiInput::default());
            {
                let mut ui = ctx.ui(Rect::from_min_size(Vec2::ZERO, vec2(400.0, 400.0)), "t");
                ui.panel("P", |ui| {
                    for label in ["A", "A much longer label than the others here"] {
                        fields.push(ui.labeled_row(label).min.x - ui.max_rect().min.x);
                    }
                });
            }
            ctx.end_frame();
        }
        assert!(fields[0] == fields[1], "lined up: {fields:?}");
        assert!(fields[0] > 384.0 * 0.4 && fields[0] <= 384.0 * 0.6, "{fields:?}");
    }

    #[test]
    fn collapsing_opens_on_click_and_remembers() {
        let mut ctx = Context::new();
        let rect = Rect::from_min_size(Vec2::ZERO, vec2(200.0, 300.0));
        let mut ran = 0;
        for (pressed, released) in [(true, false), (false, true), (false, false)] {
            ctx.begin_frame(UiInput { pointer: Some(vec2(50.0, 5.0)), primary: ButtonState { down: pressed, pressed, released }, ..Default::default() });
            {
                let mut ui = ctx.ui(rect, "t");
                ui.collapsing("Section", false, |_| ran += 1);
            }
            ctx.end_frame();
        }
        assert_eq!(ran, 2, "the body shows from the frame of the click on");
    }

    #[test]
    fn scroll_area_scrolls_and_clamps() {
        let mut ctx = Context::new();
        let rect = Rect::from_min_size(Vec2::ZERO, vec2(200.0, 300.0));
        let mut first_y = 0.0;
        for wheel in [-50.0, -10_000.0, 0.0] {
            ctx.begin_frame(UiInput { pointer: Some(vec2(50.0, 50.0)), wheel: vec2(0.0, wheel), ..Default::default() });
            {
                let mut ui = ctx.ui(rect, "t");
                ui.scroll_area("s", 100.0, |ui| {
                    first_y = ui.cursor().y;
                    for i in 0..20 {
                        ui.label(&format!("row {i}"));
                    }
                });
            }
            ctx.end_frame();
        }
        // Scrolled to the bottom: content starts well above the view
        assert!(first_y < -300.0, "{first_y}");
        assert!(first_y > -1000.0, "clamped: {first_y}");
    }

    #[test]
    fn group_wraps_its_content() {
        let mut ctx = Context::new();
        ctx.begin_frame(UiInput::default());
        let mut ui = ctx.ui(Rect::from_min_size(Vec2::ZERO, vec2(200.0, 300.0)), "t");
        ui.group(|ui| {
            ui.label("a");
            ui.label("b");
        });
        let after = ui.cursor().y;
        assert!(after > 40.0 && after < 90.0, "{after}");
    }
}

/// A scrollbar's thumb height for a view `h` tall showing content `content` tall: its share of the
/// track, at least 20 pixels, never taller than the track. (A view squeezed under 20 pixels, a
/// tool shrunk to its title, made `clamp(20.0, h)` panic: 2026-11-30, the screenshot run's
/// Creator.)
fn thumb_height(h: f32, content: f32) -> f32 {
    let h = h.max(0.0);
    (h * h / content.max(1.0)).max(20.0).min(h)
}

#[cfg(test)]
mod thumb_tests {
    use super::thumb_height;

    #[test]
    fn the_thumb_fits_the_track_however_short() {
        assert_eq!(thumb_height(100.0, 400.0), 25.0);
        assert_eq!(thumb_height(100.0, 10_000.0), 20.0, "at least 20");
        assert_eq!(thumb_height(10.0, 400.0), 10.0, "no taller than the track");
        assert_eq!(thumb_height(0.0, 400.0), 0.0);
        assert_eq!(thumb_height(-5.0, 400.0), 0.0);
    }
}
