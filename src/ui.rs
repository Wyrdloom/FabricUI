//! `Ui`: lays widgets out in a region and reports how the user interacts with them.

use crate::context::{Context, CursorIcon, Id};
use crate::geom::{Color, Rect, Vec2, vec2};
use crate::paint::{LayerId, TextureId};
use crate::text::{FontId, Galley};
use crate::theme::Theme;
use std::hash::Hash;

/// Which way widgets are placed.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Direction {
    /// Top to bottom, each widget as wide as it needs (or the full width when it asks).
    Vertical,
    /// Left to right on one row; with `wrap`, onto new rows when the row is full.
    Horizontal { wrap: bool },
}

/// What a widget responds to.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Sense {
    pub click: bool,
    pub drag: bool,
    /// Takes keyboard focus when clicked.
    pub focusable: bool,
}

impl Sense {
    pub const HOVER: Sense = Sense { click: false, drag: false, focusable: false };
    pub const CLICK: Sense = Sense { click: true, drag: false, focusable: false };
    pub const DRAG: Sense = Sense { click: true, drag: true, focusable: false };
    pub const FOCUS: Sense = Sense { click: true, drag: true, focusable: true };
}

/// How the user interacted with a widget this frame.
#[derive(Copy, Clone, Debug, Default)]
pub struct Response {
    pub id: Id,
    pub rect: Rect,
    pub enabled: bool,
    pub hovered: bool,
    /// The primary button went down on it this frame.
    pub pressed: bool,
    /// The primary button went down and up on it.
    pub clicked: bool,
    pub double_clicked: bool,
    pub secondary_clicked: bool,
    /// Held down on it (it's the active widget).
    pub is_pointer_down: bool,
    /// The button held down on it is the secondary one (a drag widget's fine adjustment).
    pub secondary_drag: bool,
    /// Pointer movement while held, this frame.
    pub drag_delta: Vec2,
    pub drag_released: bool,
    /// The widget's value changed this frame.
    pub changed: bool,
    pub has_focus: bool,
    /// Focus left it this frame (an edit finished).
    pub lost_focus: bool,
}

impl Response {
    pub fn clicked(&self) -> bool {
        self.clicked
    }
    pub fn changed(&self) -> bool {
        self.changed
    }
    pub fn hovered(&self) -> bool {
        self.hovered
    }
    /// Combines two responses for one composite widget (e.g. a label and its field).
    pub fn union(mut self, o: Response) -> Response {
        self.rect = self.rect.union(&o.rect);
        self.hovered |= o.hovered;
        self.pressed |= o.pressed;
        self.clicked |= o.clicked;
        self.double_clicked |= o.double_clicked;
        self.secondary_clicked |= o.secondary_clicked;
        self.is_pointer_down |= o.is_pointer_down;
        self.secondary_drag |= o.secondary_drag;
        self.drag_released |= o.drag_released;
        self.changed |= o.changed;
        self.has_focus |= o.has_focus;
        self.lost_focus |= o.lost_focus;
        self
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Layout {
    pub max_rect: Rect,
    pub cursor: Vec2,
    pub dir: Direction,
    /// Everything allocated so far.
    pub used: Rect,
    /// Tallest widget on the current row (horizontal layouts).
    pub row_height: f32,
}

impl Layout {
    fn new(max_rect: Rect, dir: Direction) -> Layout {
        Layout { max_rect, cursor: max_rect.min, dir, used: Rect::NOTHING, row_height: 0.0 }
    }
}

pub struct Ui<'a> {
    pub(crate) ctx: &'a mut Context,
    pub(crate) id: Id,
    pub(crate) layout: Layout,
    pub(crate) clip: Rect,
    pub(crate) layer: LayerId,
    pub(crate) enabled: bool,
    /// Widgets declared so far (their automatic ids).
    pub(crate) counter: u64,
    /// Panels flowing into columns (see `flow`): None, one after another down the UI.
    pub(crate) flow: Option<Flow>,
}

/// Panels flowing into columns (`Ui::flow`), as they're placed.
pub(crate) struct Flow {
    id: Id,
    /// The columns: how many, their width and the gap between, where the first starts (x, y),
    /// and how far down each is filled.
    cols: usize,
    col_w: f32,
    gap: f32,
    origin: Vec2,
    bottoms: Vec<f32>,
    /// The column panels go in now, and whether each has had one.
    col: usize,
    started: Vec<bool>,
    /// Last frame's panel heights, in order, and how tall a column should be (their total over
    /// the columns): this frame's panels go to the next column once one is that full.
    last: Vec<f32>,
    target: f32,
    /// This frame's panel heights, as they're placed.
    heights: Vec<f32>,
}

/// What a flow keeps from frame to frame: its panels' heights.
#[derive(Default, Clone)]
struct FlowMemory {
    heights: Vec<f32>,
}

impl<'a> Ui<'a> {
    pub(crate) fn root(ctx: &'a mut Context, rect: Rect, id: Id) -> Ui<'a> {
        Ui { ctx, id, layout: Layout::new(rect, Direction::Vertical), clip: rect, layer: LayerId::Background, enabled: true, counter: 0, flow: None }
    }

    pub fn ctx(&mut self) -> &mut Context {
        self.ctx
    }
    pub fn theme(&self) -> &Theme {
        &self.ctx.theme
    }
    pub fn id(&self) -> Id {
        self.id
    }
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }
    /// The region widgets are placed in.
    pub fn max_rect(&self) -> Rect {
        self.layout.max_rect
    }
    pub fn clip_rect(&self) -> Rect {
        self.clip
    }
    /// The next free position.
    pub fn cursor(&self) -> Vec2 {
        self.layout.cursor
    }
    /// Width left on the current row.
    pub fn available_width(&self) -> f32 {
        (self.layout.max_rect.max.x - self.layout.cursor.x).max(0.0)
    }
    /// Everything this UI has placed so far.
    pub fn used_rect(&self) -> Rect {
        if self.layout.used.min.x.is_finite() {
            self.layout.used
        } else {
            Rect::from_min_size(self.layout.max_rect.min, Vec2::ZERO)
        }
    }

    /// An id for the next widget: from this UI's id and its position among its siblings.
    pub fn next_id(&mut self) -> Id {
        self.counter += 1;
        self.id.with(self.counter)
    }
    /// An id from a source of your own (stable when the widgets around it change).
    pub fn make_id(&self, source: impl Hash) -> Id {
        self.id.with(source)
    }

    // --- Layout ---------------------------------------------------------------------

    /// Reserves `size` at the cursor and moves past it. A width of `f32::INFINITY` takes the
    /// rest of the row.
    pub fn allocate(&mut self, size: Vec2) -> Rect {
        let spacing = self.ctx.theme.item_spacing;
        let l = &mut self.layout;
        let w = if size.x.is_infinite() { (l.max_rect.max.x - l.cursor.x).max(0.0) } else { size.x };
        let rect = match l.dir {
            Direction::Vertical => {
                let r = Rect::from_min_size(vec2(l.cursor.x, l.cursor.y), vec2(w, size.y));
                l.cursor.y += size.y + spacing.y;
                r
            }
            Direction::Horizontal { wrap } => {
                if wrap && l.cursor.x > l.max_rect.min.x && l.cursor.x + w > l.max_rect.max.x {
                    l.cursor.x = l.max_rect.min.x;
                    l.cursor.y += l.row_height + spacing.y;
                    l.row_height = 0.0;
                }
                let r = Rect::from_min_size(l.cursor, vec2(w, size.y));
                l.cursor.x += w + spacing.x;
                l.row_height = l.row_height.max(size.y);
                r
            }
        };
        l.used = l.used.union(&rect);
        rect
    }

    /// Empty space along the layout direction.
    pub fn add_space(&mut self, amount: f32) {
        match self.layout.dir {
            Direction::Vertical => self.layout.cursor.y += amount,
            Direction::Horizontal { .. } => self.layout.cursor.x += amount,
        }
    }

    /// Panels (`panel`, `group`) placed by `f` flowing into columns across the width (2026-11-30,
    /// Erik: tools set wide in the Creator's grid used to stretch every row across all of it):
    /// as many columns as fit at least `min_column` wide. Each panel goes at the bottom of the
    /// column being filled, the next column taken once one is as tall as its share (the panels'
    /// heights as last drawn, over the columns), so they keep their order, down then across.
    /// What's placed between panels follows on in the same column. No more columns than it has
    /// panels, and none wider than twice `min_column` (a tool with one panel, placed wide,
    /// doesn't stretch its rows across it all). Narrower than two columns, it's as without.
    /// `id_source` keeps its panels' heights from frame to frame.
    pub fn flow<R>(&mut self, id_source: impl Hash, min_column: f32, f: impl FnOnce(&mut Ui) -> R) -> R {
        let gap = self.ctx.theme.item_spacing.x * 2.0;
        let w = self.available_width();
        let min_column = min_column.max(1.0);
        let fit = (((w + gap) / (min_column + gap)).floor() as usize).clamp(1, 8);
        if fit < 2 || self.flow.is_some() || !matches!(self.layout.dir, Direction::Vertical) {
            return f(self);
        }
        let id = self.make_id(("flow", id_source));
        let last = self.ctx.state::<FlowMemory>(id).heights.clone();
        let total: f32 = last.iter().sum();
        // (As many columns as panels, as last drawn: all that fit before they're known)
        let cols = if last.is_empty() { fit } else { last.len().clamp(1, fit) };
        let col_w = ((w - gap * (cols - 1) as f32) / cols as f32).min(min_column * 2.0);
        let origin = self.layout.cursor;
        let saved = self.layout.max_rect;
        self.flow = Some(Flow { id, cols, col_w, gap, origin, bottoms: vec![origin.y; cols], col: 0, started: vec![false; cols], last, target: total / cols as f32, heights: Vec::new() });
        self.layout.max_rect.min.x = origin.x;
        self.layout.max_rect.max.x = origin.x + col_w;
        let r = f(self);
        let mut fl = self.flow.take().unwrap();
        fl.bottoms[fl.col] = fl.bottoms[fl.col].max(self.layout.cursor.y);
        *self.ctx.state::<FlowMemory>(fl.id) = FlowMemory { heights: std::mem::take(&mut fl.heights) };
        let bottom = fl.bottoms.iter().copied().fold(origin.y, f32::max);
        self.layout.max_rect = saved;
        self.layout.cursor = vec2(origin.x, bottom);
        let used = Rect::from_min_max(origin, vec2(origin.x + w, bottom));
        self.layout.used = self.layout.used.union(&used);
        r
    }

    /// In a flow (see `flow`), the next panel's place: the column it goes in, its cursor and
    /// width set to there. Nothing outside a flow.
    pub(crate) fn flow_place(&mut self) {
        let cursor_y = self.layout.cursor.y;
        let Some(fl) = self.flow.as_mut() else { return };
        // (What's been placed since the last panel is the column's too)
        fl.bottoms[fl.col] = fl.bottoms[fl.col].max(cursor_y);
        let k = fl.heights.len();
        let next = fl.last.get(k).copied().unwrap_or(0.0);
        let filled = fl.bottoms[fl.col] - fl.origin.y;
        if fl.started[fl.col] && fl.col + 1 < fl.cols && filled + next * 0.5 > fl.target {
            fl.col += 1;
            // (What's left shared among the columns left: a tall panel taking more than its
            // share doesn't leave the last columns empty)
            let rest: f32 = fl.last.iter().skip(k).sum();
            fl.target = rest / (fl.cols - fl.col) as f32;
        }
        let x = fl.origin.x + fl.col as f32 * (fl.col_w + fl.gap);
        let (y, w) = (fl.bottoms[fl.col], fl.col_w);
        self.layout.max_rect.min.x = x;
        self.layout.max_rect.max.x = x + w;
        self.layout.cursor = vec2(x, y);
    }

    /// In a flow, a panel placed (from `top` down to the cursor now).
    pub(crate) fn flow_placed(&mut self, top: f32) {
        let cursor_y = self.layout.cursor.y;
        let Some(fl) = self.flow.as_mut() else { return };
        fl.heights.push(cursor_y - top);
        fl.started[fl.col] = true;
        fl.bottoms[fl.col] = cursor_y;
    }

    /// A child UI placed in `rect` (doesn't reserve space in this one).
    pub fn child_ui(&mut self, rect: Rect, dir: Direction) -> Ui<'_> {
        let id = self.next_id();
        Ui {
            ctx: self.ctx,
            id,
            layout: Layout::new(rect, dir),
            clip: self.clip,
            layer: self.layer,
            enabled: self.enabled,
            counter: 0,
            flow: None,
        }
    }

    /// A child UI placed in `rect` whose drawing is clipped to it (a card, a pane). Doesn't
    /// reserve space in this one.
    pub fn child_ui_clipped(&mut self, rect: Rect, dir: Direction) -> Ui<'_> {
        let clip = self.clip.intersect(&rect);
        let mut child = self.child_ui(rect, dir);
        child.clip = clip;
        child
    }

    /// Reserves `rect` (anywhere: placed by hand) as used, so containers (a scroll area) count it.
    pub fn reserve(&mut self, rect: Rect) {
        self.layout.used = self.layout.used.union(&rect);
        if let Direction::Vertical = self.layout.dir {
            self.layout.cursor.y = self.layout.cursor.y.max(rect.max.y + self.ctx.theme.item_spacing.y);
        }
    }

    /// Runs `f` in a child UI at the cursor, then reserves what it used.
    fn scope<R>(&mut self, dir: Direction, max_width: f32, f: impl FnOnce(&mut Ui) -> R) -> (R, Rect) {
        let start = self.layout.cursor;
        let rect = Rect::from_min_max(start, vec2(start.x + max_width, self.layout.max_rect.max.y.max(start.y + 1e5)));
        let (r, used) = {
            let mut child = self.child_ui(rect, dir);
            let r = f(&mut child);
            (r, child.layout.used)
        };
        // Nothing placed leaves `used` empty (infinite min)
        let size = if used.min.x.is_finite() { used.max - start } else { Vec2::ZERO };
        let alloc = self.allocate(size.max(Vec2::ZERO));
        (r, alloc)
    }

    /// Widgets left to right on one row.
    pub fn horizontal<R>(&mut self, f: impl FnOnce(&mut Ui) -> R) -> R {
        let w = self.available_width();
        self.scope(Direction::Horizontal { wrap: false }, w, f).0
    }

    /// Widgets left to right, wrapping onto new rows.
    pub fn horizontal_wrapped<R>(&mut self, f: impl FnOnce(&mut Ui) -> R) -> R {
        let w = self.available_width();
        self.scope(Direction::Horizontal { wrap: true }, w, f).0
    }

    /// Widgets top to bottom (useful inside a horizontal layout).
    pub fn vertical<R>(&mut self, f: impl FnOnce(&mut Ui) -> R) -> R {
        let w = self.available_width();
        self.scope(Direction::Vertical, w, f).0
    }

    /// Widgets top to bottom in a column `width` wide.
    pub fn vertical_sized<R>(&mut self, width: f32, f: impl FnOnce(&mut Ui) -> R) -> R {
        self.scope(Direction::Vertical, width, f).0
    }

    /// Indented content.
    pub fn indent<R>(&mut self, f: impl FnOnce(&mut Ui) -> R) -> R {
        let indent = self.ctx.theme.indent;
        self.horizontal(|ui| {
            ui.add_space(indent - ui.ctx.theme.item_spacing.x);
            ui.vertical(f)
        })
    }

    /// `count` equal columns across the row; `f` runs once per column with its index.
    pub fn columns(&mut self, count: usize, mut f: impl FnMut(usize, &mut Ui)) {
        let count = count.max(1);
        let gap = self.ctx.theme.item_spacing.x;
        let start = self.layout.cursor;
        let total = self.available_width();
        let w = (total - gap * (count - 1) as f32) / count as f32;
        let mut bottom = start.y;
        for i in 0..count {
            let x = start.x + i as f32 * (w + gap);
            let rect = Rect::from_min_max(vec2(x, start.y), vec2(x + w, start.y + 1e5));
            let mut child = self.child_ui(rect, Direction::Vertical);
            f(i, &mut child);
            if child.layout.used.min.x.is_finite() {
                bottom = bottom.max(child.layout.used.max.y);
            }
        }
        self.allocate(vec2(total, bottom - start.y));
    }

    /// Runs `f` with an id scope, so widgets in lists keep their ids when items move.
    pub fn push_id<R>(&mut self, source: impl Hash, f: impl FnOnce(&mut Ui) -> R) -> R {
        let id = self.id.with(source);
        let saved = (self.id, self.counter);
        self.id = id;
        self.counter = 0;
        let r = f(self);
        self.id = saved.0;
        self.counter = saved.1;
        r
    }

    /// Runs `f` with widgets disabled when `enabled` is false.
    pub fn add_enabled<R>(&mut self, enabled: bool, f: impl FnOnce(&mut Ui) -> R) -> R {
        let saved = self.enabled;
        self.enabled &= enabled;
        let r = f(self);
        self.enabled = saved;
        r
    }

    // --- Interaction ------------------------------------------------------------------

    /// Hit-tests `rect` for widget `id` and updates the shared interaction state.
    pub fn interact(&mut self, rect: Rect, id: Id, sense: Sense) -> Response {
        let input = &self.ctx.input;
        let mem = &mut self.ctx.memory;
        let mut r = Response { id, rect, enabled: self.enabled, ..Default::default() };
        let pointer = input.pointer;
        let blocked = self.layer == LayerId::Background
            && pointer.is_some_and(|p| mem.popup_rects_prev.iter().any(|pr| pr.contains(p)));
        let over = pointer.is_some_and(|p| rect.contains(p) && self.clip.contains(p)) && !blocked;
        let someone_else_active = mem.active.is_some_and(|a| a != id);
        r.has_focus = mem.focus == Some(id);
        if !self.enabled {
            r.hovered = over && !someone_else_active;
            return r;
        }
        r.hovered = over && !someone_else_active;
        if r.hovered {
            // (for tooltips)
            mem.hovered_this_frame = Some(id);
        }
        if r.hovered && (sense.click || sense.drag || sense.focusable) {
            self.ctx.output.wants_pointer = true;
        }
        if !(sense.click || sense.drag || sense.focusable) {
            return r;
        }
        // Movement counts from the frame a drag starts (not from where the pointer was before)
        let mut started = false;
        if r.hovered && input.primary.pressed {
            started = true;
            mem.active = Some(id);
            mem.active_secondary = false;
            mem.drag_origin = pointer.unwrap_or_default();
            r.pressed = true;
            if sense.focusable {
                mem.focus = Some(id);
                mem.focus_claimed = true;
                r.has_focus = true;
            }
        }
        if r.hovered && input.secondary.pressed && sense.drag && mem.active.is_none() {
            // Drag widgets also take the secondary button (for fine adjustment)
            started = true;
            mem.active = Some(id);
            mem.active_secondary = true;
            mem.drag_origin = pointer.unwrap_or_default();
        }
        if r.hovered && input.secondary.released && !(mem.active == Some(id) && mem.active_secondary) {
            r.secondary_clicked = true;
        }
        if mem.active == Some(id) && mem.active_secondary {
            r.is_pointer_down = input.secondary.down;
            r.secondary_drag = true;
            if let (Some(p), Some(prev), false) = (pointer, self.ctx.prev_pointer, started) {
                r.drag_delta = p - prev;
            }
            r.drag_released = input.secondary.released;
        } else if mem.active == Some(id) {
            r.is_pointer_down = input.primary.down;
            if let (Some(p), Some(prev), false) = (pointer, self.ctx.prev_pointer, started) {
                if sense.drag {
                    r.drag_delta = p - prev;
                }
            }
            if input.primary.released {
                r.drag_released = true;
                if r.hovered {
                    r.clicked = true;
                    let now = input.time;
                    r.double_clicked = mem.last_click.is_some_and(|(lid, t)| lid == id && now - t < 0.35);
                    mem.last_click = Some((id, now));
                }
            }
        }
        r
    }

    /// The pointer's look this frame (the app shows it: `FrameOutput::cursor`).
    pub fn set_cursor_icon(&mut self, c: CursorIcon) {
        self.ctx.output.cursor = c;
    }

    // --- Painting helpers -------------------------------------------------------------

    /// A solid four-cornered shape (see `Painter::corners`).
    pub fn paint_corners(&mut self, c: [Vec2; 4], color: Color) {
        self.ctx.painter.corners(self.layer, self.clip, c, color);
    }

    pub fn paint_rect(&mut self, r: Rect, color: Color, radius: f32) {
        self.ctx.painter.rect(self.layer, self.clip, r, color, radius);
    }
    pub fn paint_stroke(&mut self, r: Rect, color: Color, radius: f32, width: f32) {
        self.ctx.painter.rect_stroke(self.layer, self.clip, r, color, radius, width);
    }
    /// A small triangle in `r`: pointing down (open) or right (closed), as collapsing sections
    /// draw theirs.
    pub fn paint_arrow(&mut self, r: Rect, color: Color, down: bool) {
        self.ctx.painter.triangle(self.layer, self.clip, r, color, down);
    }
    /// A triangle filling `r`, pointing right (0), down (1), left (2) or up (3).
    pub fn paint_triangle(&mut self, r: Rect, color: Color, dir: u8) {
        self.ctx.painter.triangle_to(self.layer, self.clip, r, color, dir);
    }
    /// A registered texture (see `UiRenderer::register_texture`) filling `r`, tinted.
    pub fn paint_image(&mut self, texture: TextureId, r: Rect, tint: Color) {
        self.ctx.painter.image(self.layer, self.clip, texture, r, Rect::from_min_max(crate::geom::vec2(0.0, 0.0), crate::geom::vec2(1.0, 1.0)), tint);
    }
    /// Part of a registered texture (`uv`: its share of it, 0..1) filling `r`, tinted: a picture
    /// cropped to fit `r` without stretching.
    pub fn paint_image_uv(&mut self, texture: TextureId, r: Rect, uv: Rect, tint: Color) {
        self.ctx.painter.image(self.layer, self.clip, texture, r, uv, tint);
    }
    pub fn paint_galley(&mut self, pos: Vec2, galley: &Galley, color: Color) {
        self.ctx.painter.text(self.layer, self.clip, pos, galley, color);
    }
    pub fn layout_text(&mut self, text: &str, size: f32, wrap: Option<f32>) -> Galley {
        self.ctx.fonts.layout(text, FontId::DEFAULT, size, wrap)
    }
    /// `layout_text` in font `font` (one added to the context's fonts).
    pub fn layout_text_in(&mut self, text: &str, font: FontId, size: f32, wrap: Option<f32>) -> Galley {
        self.ctx.fonts.layout(text, font, size, wrap)
    }

    // --- Dragging things about ------------------------------------------------------------

    /// Where the pointer is (None: outside the window).
    pub fn pointer(&self) -> Option<Vec2> {
        self.ctx.input.pointer
    }
    /// Whether the primary button is held.
    pub fn primary_down(&self) -> bool {
        self.ctx.input.primary.down
    }
    /// A rectangle drawn above everything else, unclipped (a dragged thing, a drop marker).
    pub fn paint_rect_on_top(&mut self, r: Rect, color: Color, radius: f32) {
        self.ctx.painter.rect(LayerId::Popup, Rect::EVERYTHING, r, color, radius);
    }
    /// Text drawn above everything else, unclipped.
    pub fn paint_text_on_top(&mut self, pos: Vec2, text: &str, color: Color) {
        let size = self.ctx.theme.text_size;
        let g = self.layout_text(text, size, None);
        self.ctx.painter.text(LayerId::Popup, Rect::EVERYTHING, pos, &g, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{ButtonState, UiInput};

    fn frame(ctx: &mut Context, pointer: Vec2, pressed: bool, released: bool, f: impl FnOnce(&mut Ui)) {
        let input = UiInput {
            pointer: Some(pointer),
            primary: ButtonState { down: pressed, pressed, released },
            ..Default::default()
        };
        ctx.begin_frame(input);
        {
            let mut ui = ctx.ui(Rect::from_min_size(Vec2::ZERO, vec2(300.0, 400.0)), "t");
            f(&mut ui);
        }
        ctx.end_frame();
    }

    #[test]
    fn vertical_and_horizontal_allocation() {
        let mut ctx = Context::new();
        ctx.begin_frame(UiInput::default());
        let mut ui = ctx.ui(Rect::from_min_size(Vec2::ZERO, vec2(200.0, 400.0)), "t");
        let a = ui.allocate(vec2(50.0, 20.0));
        let b = ui.allocate(vec2(f32::INFINITY, 10.0));
        assert_eq!(a.min, vec2(0.0, 0.0));
        assert_eq!(b.min.y, 20.0 + ui.theme().item_spacing.y);
        assert_eq!(b.width(), 200.0);
        let (c, d) = ui.horizontal(|ui| (ui.allocate(vec2(30.0, 12.0)), ui.allocate(vec2(30.0, 18.0))));
        assert_eq!(c.min.y, d.min.y);
        assert!(d.min.x > c.max.x);
        let next = ui.allocate(vec2(10.0, 10.0));
        assert!(next.min.y >= d.max.y, "the row's height is reserved");
    }

    #[test]
    fn click_needs_press_and_release_on_the_widget() {
        let mut ctx = Context::new();
        let r = Rect::from_min_size(vec2(10.0, 10.0), vec2(50.0, 20.0));
        let mut clicked = false;
        frame(&mut ctx, vec2(20.0, 15.0), true, false, |ui| {
            let id = ui.next_id();
            clicked |= ui.interact(r, id, Sense::CLICK).clicked;
        });
        frame(&mut ctx, vec2(20.0, 15.0), false, true, |ui| {
            let id = ui.next_id();
            clicked |= ui.interact(r, id, Sense::CLICK).clicked;
        });
        assert!(clicked);
        // Pressed elsewhere, released on it: no click
        let mut clicked = false;
        frame(&mut ctx, vec2(200.0, 200.0), true, false, |ui| {
            let id = ui.next_id();
            clicked |= ui.interact(r, id, Sense::CLICK).clicked;
        });
        frame(&mut ctx, vec2(20.0, 15.0), false, true, |ui| {
            let id = ui.next_id();
            clicked |= ui.interact(r, id, Sense::CLICK).clicked;
        });
        assert!(!clicked);
    }

    #[test]
    fn ids_are_stable_and_scoped() {
        let mut ctx = Context::new();
        ctx.begin_frame(UiInput::default());
        let mut ui = ctx.ui(Rect::from_min_size(Vec2::ZERO, vec2(100.0, 100.0)), "t");
        let a = ui.next_id();
        let b = ui.next_id();
        assert_ne!(a, b);
        let in_list = ui.push_id(7, |ui| ui.next_id());
        let again = ui.push_id(7, |ui| ui.next_id());
        assert_eq!(in_list, again);
    }
}
