//! `Ui`: lays widgets out in a region and reports how the user interacts with them.

use crate::access::{AccessAction, AccessNode, AccessTree, Role};
use crate::context::{Context, CursorIcon, Id};
use crate::input::{InputEvent, Key, Modifiers};
use crate::geom::{Color, Rect, Vec2, vec2};
use crate::paint::{LayerId, TextureId};
use crate::text::{FontId, Galley};
use crate::theme::Theme;
use std::hash::Hash;

/// Seconds and points within which presses count as a double or triple click: one constant for
/// every widget that counts them (`interact`, rich text, the code editor).
pub(crate) const MULTI_CLICK_TIME: f64 = 0.35;
pub(crate) const MULTI_CLICK_DISTANCE: f32 = 4.0;
/// How far the pointer moves, held on a widget, before it's a drag and not a click: one
/// constant for every widget that tells them apart (fields, the terminal, rich text, the code
/// editor, tabs, drag and drop).
pub(crate) const DRAG_THRESHOLD: f32 = 4.0;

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
    /// Takes keyboard focus when clicked, and the keys while it has it (a text field).
    pub focusable: bool,
    /// In the Tab order: Tab reaches it, and Enter or Space press it when it isn't a text field.
    pub tab: bool,
}

impl Sense {
    pub const HOVER: Sense = Sense { click: false, drag: false, focusable: false, tab: false };
    pub const CLICK: Sense = Sense { click: true, drag: false, focusable: false, tab: true };
    /// Dragged, and not in the Tab order (a scrollbar).
    pub const DRAG: Sense = Sense { click: true, drag: true, focusable: false, tab: false };
    pub const FOCUS: Sense = Sense { click: true, drag: true, focusable: true, tab: true };
    /// Clicked, and not in the Tab order (a part of a widget that Tab reaches another way).
    pub const CLICK_NO_TAB: Sense = Sense { click: true, drag: false, focusable: false, tab: false };
    /// Dragged, and in the Tab order (a slider, changed with the arrow keys).
    pub const DRAG_TAB: Sense = Sense { click: true, drag: true, focusable: false, tab: true };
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
    /// The second click of quick ones in a row at about the same place.
    pub double_clicked: bool,
    /// The third: after it, the next click starts again, as desktop toolkits count them (a
    /// triple click is never a second double click).
    pub triple_clicked: bool,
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
    /// Held with the primary button, or let go of it this frame: a drag follows the pointer
    /// in the frame it's let go too, where it may have moved (or been pressed: the press and
    /// the release can come in one frame).
    pub(crate) fn primary_held(&self) -> bool {
        (self.is_pointer_down || self.drag_released) && !self.secondary_drag
    }
    /// Combines two responses for one composite widget (e.g. a label and its field).
    pub fn union(mut self, o: Response) -> Response {
        self.rect = self.rect.union(&o.rect);
        self.hovered |= o.hovered;
        self.pressed |= o.pressed;
        self.clicked |= o.clicked;
        self.double_clicked |= o.double_clicked;
        self.triple_clicked |= o.triple_clicked;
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
    /// The accessibility node widgets placed here hang under.
    pub(crate) access_parent: Id,
    /// The focus scope widgets placed here are in (a modal dialog's), for Tab.
    pub(crate) focus_scope: Option<Id>,
    /// Inside a scroll area (None outside one, and in a popup): what could be seen here were
    /// every scroll area round it scrolled to it, its clip without their tops and bottoms (cut
    /// by the panes placed in them, as `clip` is; across, `clip` says). A widget out of sight
    /// in it can be scrolled into view when the keyboard reaches it.
    pub(crate) scroll_view: Option<Rect>,
    /// The region text placed here is selected in (see `text_select`): a drag selects text of
    /// one region. The root UI's, a popup's, or `text_region`'s; None: not selectable.
    pub(crate) text_region: Option<Id>,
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

/// Tags the automatic ids' sources (`Ui::next_id`), so a number given to `push_id` or `make_id`
/// never makes one of them.
pub(crate) const AUTO: &str = "\u{0}fabric-ui auto id";

/// `v`, or `or` when it isn't a finite number (NaN or infinite from the app's arithmetic).
pub(crate) fn finite_or(v: f32, or: f32) -> f32 {
    if v.is_finite() { v } else { or }
}

/// `r` with nothing that isn't a finite number: a corner that isn't at `at`, and a far corner
/// that isn't at the near one (no size).
pub(crate) fn sane_rect(r: Rect, at: Vec2) -> Rect {
    let min = vec2(finite_or(r.min.x, at.x), finite_or(r.min.y, at.y));
    let max = vec2(finite_or(r.max.x, min.x), finite_or(r.max.y, min.y));
    Rect::from_min_max(min, max)
}

/// What a flow keeps from frame to frame: its panels' heights.
#[derive(Default, Clone)]
struct FlowMemory {
    heights: Vec<f32>,
}

/// The least width left in a wrapping row that something filling the row is put in, rather than on the next row.
const LEAST_FILL: f32 = 100.0;

impl<'a> Ui<'a> {
    pub(crate) fn root(ctx: &'a mut Context, rect: Rect, id: Id) -> Ui<'a> {
        let rect = sane_rect(rect, Vec2::ZERO);
        ctx.access.node(id, AccessTree::ROOT, Role::Group, rect);
        ctx.memory.screen_rect = ctx.memory.screen_rect.union(&rect);
        Ui { ctx, id, layout: Layout::new(rect, Direction::Vertical), clip: rect, layer: LayerId::Background, enabled: true, counter: 0, flow: None, access_parent: id, focus_scope: None, scroll_view: None, text_region: Some(id) }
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
    /// Which way widgets are placed: down, or along a row.
    pub fn direction(&self) -> Direction {
        self.layout.dir
    }
    /// The next free position.
    pub fn cursor(&self) -> Vec2 {
        self.layout.cursor
    }
    /// Width left on the current row.
    pub fn available_width(&self) -> f32 {
        (self.layout.max_rect.max.x - self.layout.cursor.x).max(0.0)
    }
    /// The width something `want` wide (its whole width, unwrapped) is laid out in: what's left of the row, or in a row
    /// that wraps, the row's whole width when it doesn't fit what's left but fits a row of its own, since it goes onto
    /// the next row whole rather than wrapping its text in what was left (2026-12-09: a checkbox's label after a long
    /// heading broke onto two lines beside it).
    pub(crate) fn room_for(&self, want: f32) -> f32 {
        let left = self.available_width();
        let l = &self.layout;
        let row = l.max_rect.width().max(0.0);
        match l.dir {
            Direction::Horizontal { wrap: true } if l.cursor.x > l.max_rect.min.x && want > left => row,
            _ => left,
        }
    }

    /// Everything this UI has placed so far.
    pub fn used_rect(&self) -> Rect {
        if self.layout.used.min.x.is_finite() {
            self.layout.used
        } else {
            Rect::from_min_size(self.layout.max_rect.min, Vec2::ZERO)
        }
    }

    /// An id for the next widget: from this UI's id and its position among its siblings. Its
    /// source is tagged (`AUTO`), so it's never the id `push_id` or `make_id` give a number (a
    /// list's index) in the same UI.
    pub fn next_id(&mut self) -> Id {
        self.counter += 1;
        self.id.with((AUTO, self.counter))
    }
    /// An id from a source of your own (stable when the widgets around it change).
    pub fn make_id(&self, source: impl Hash) -> Id {
        self.id.with(source)
    }

    // --- Layout ---------------------------------------------------------------------

    /// Reserves `size` at the cursor and moves past it. A width of `f32::INFINITY` takes the
    /// rest of the row, or in a row that wraps, the next one when too little is left to use.
    pub fn allocate(&mut self, size: Vec2) -> Rect {
        let spacing = self.ctx.theme.item_spacing;
        // (A size that isn't a number, or is infinite other than the rest of the row, is none)
        let size = vec2(if size.x == f32::INFINITY { size.x } else { finite_or(size.x, 0.0) }, finite_or(size.y, 0.0));
        let l = &mut self.layout;
        let left = (l.max_rect.max.x - l.cursor.x).max(0.0);
        // (What fills the row, as a text field does, goes onto the next one in a row that wraps when too little is left
        // to use: a second field after one that filled the row had no width at all, 2026-12-22)
        let next_row = matches!(l.dir, Direction::Horizontal { wrap: true }) && l.cursor.x > l.max_rect.min.x && left < LEAST_FILL.min(l.max_rect.width());
        let w = if size.x.is_infinite() { if next_row { l.max_rect.width().max(0.0) } else { left } } else { size.x };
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
        let amount = finite_or(amount, 0.0);
        match self.layout.dir {
            Direction::Vertical => self.layout.cursor.y += amount,
            Direction::Horizontal { .. } => self.layout.cursor.x += amount,
        }
        // (Space added is room taken: after a child's last widget it's part of the child, as a table cell's padding
        // under its text is. Space taken back never shrinks what's held.)
        if amount > 0.0 {
            let at = self.layout.cursor;
            self.layout.used = self.layout.used.union(&Rect::from_min_max(at, at));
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
        self.child_ui_with_id(rect, dir, id)
    }

    /// A child UI with ids made from `id`, not from its place among this UI's widgets: a popup,
    /// which comes and goes without changing the ids of the widgets after it (their state,
    /// and focus on them, would otherwise be lost while it's open).
    pub(crate) fn child_ui_with_id(&mut self, rect: Rect, dir: Direction, id: Id) -> Ui<'_> {
        let rect = sane_rect(rect, self.layout.cursor);
        Ui {
            ctx: self.ctx,
            id,
            layout: Layout::new(rect, dir),
            clip: self.clip,
            layer: self.layer,
            enabled: self.enabled,
            counter: 0,
            flow: None,
            access_parent: self.access_parent,
            focus_scope: self.focus_scope,
            scroll_view: self.scroll_view,
            text_region: self.text_region,
        }
    }

    /// A child UI placed in `rect` whose drawing is clipped to it (a card, a pane). Doesn't
    /// reserve space in this one.
    pub fn child_ui_clipped(&mut self, rect: Rect, dir: Direction) -> Ui<'_> {
        let rect = sane_rect(rect, self.layout.cursor);
        let clip = self.clip.intersect(&rect);
        let mut child = self.child_ui(rect, dir);
        child.clip = clip;
        child.scroll_view = child.scroll_view.map(|v| v.intersect(&rect));
        child
    }

    /// Reserves `rect` (anywhere: placed by hand) as used, so containers (a scroll area) count it.
    pub fn reserve(&mut self, rect: Rect) {
        if !(rect.min.x.is_finite() && rect.min.y.is_finite() && rect.max.x.is_finite() && rect.max.y.is_finite()) {
            return;
        }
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
        let area = self.current_area();
        let ring_area = self.ctx.painter.current_area().map(|(i, _)| i).filter(|_| self.layer != LayerId::Background);
        // (Behind an open modal dialog nothing takes the pointer, in whichever root UI it's in)
        let blocked = self.behind_modal() || self.ctx.input.pointer.is_some_and(|p| self.ctx.pointer_blocked(p, area));
        // A modal dialog opened while this was held (a slider or splitter dragged, a tab):
        // the drag ends, unreleased, so moving over the dialog changes nothing behind it
        if self.ctx.memory.active == Some(id) && self.behind_modal() {
            self.ctx.memory.active = None;
            self.ctx.memory.active_dragged = false;
        }
        self.note_scope(id);
        // A press held on a widget whose id changed while held (something new drawn before it between press and
        // release) stays with it: the widget drawn where it was pressed, under the pointer, before its old id is
        // (2026-12-09: a video's first picture coming in between the press and release of Play lost the click)
        if (sense.click || sense.drag) && !blocked {
            let mem = &mut self.ctx.memory;
            // (Its old id taken by another widget elsewhere, it isn't seen: only where it was pressed)
            if mem.active == Some(id) && mem.active_rect == rect {
                mem.active_seen = true;
            } else if mem.active != Some(id) && mem.active.is_some() && !mem.active_seen && mem.active_rect == rect && self.enabled && self.ctx.input.pointer.is_some_and(|p| rect.contains(p) && self.clip.contains(p)) {
                mem.active = Some(id);
                mem.active_seen = true;
            }
        }
        let input = &self.ctx.input;
        let mem = &mut self.ctx.memory;
        let mut r = Response { id, rect, enabled: self.enabled, ..Default::default() };
        let pointer = input.pointer;
        let over = pointer.is_some_and(|p| rect.contains(p) && self.clip.contains(p)) && !blocked;
        let someone_else_active = mem.active.is_some_and(|a| a != id);
        r.has_focus = mem.focus == Some(id);
        mem.hit_rects.insert(id, rect.intersect(&self.clip));
        if !self.enabled {
            // A widget drawn disabled gives up focus, so it takes no keys
            if r.has_focus {
                mem.set_focus(None);
                r.has_focus = false;
            }
            r.hovered = over && !someone_else_active;
            return r;
        }
        if r.has_focus {
            mem.focus_ring = Some((rect, self.clip, self.layer, ring_area));
        }
        r.hovered = over && !someone_else_active;
        if r.hovered {
            // (for tooltips)
            mem.hovered_this_frame = Some(id);
        }
        if r.hovered && (sense.click || sense.drag || sense.focusable) {
            self.ctx.output.wants_pointer = true;
        }
        if sense.tab {
            self.tab_stop(id, rect);
        }
        if !(sense.click || sense.drag || sense.focusable) {
            return r;
        }
        self.ctx.memory.focus_targets.insert(id);
        // (The first drawn there takes a press: a button before the row it's in, a row before its list)
        if r.hovered && self.ctx.memory.pointer_target.is_none() {
            self.ctx.memory.pointer_target = Some(id);
        }
        if sense.click {
            self.ctx.memory.clickable_now.insert(id);
        }
        // Pressed from the keyboard (Enter or Space while focused, in view and not behind a
        // modal dialog), or by a screen reader
        if sense.click && !sense.focusable {
            let keyed = r.has_focus && self.keys_reach(rect) && (self.consume_plain_key(Key::Enter) || self.consume_plain_key(Key::Space));
            let asked = self.take_access_request(id, |a| *a == AccessAction::Click).is_some();
            if keyed || asked {
                r.clicked = true;
            }
        }
        let input = &self.ctx.input;
        let mem = &mut self.ctx.memory;
        // Movement counts from the frame a drag starts (not from where the pointer was before)
        let mut started = false;
        if r.hovered && input.primary.pressed {
            started = true;
            mem.active = Some(id);
            mem.active_secondary = false;
            mem.active_dragged = false;
            mem.drag_origin = pointer.unwrap_or_default();
            mem.active_rect = rect;
            mem.active_seen = true;
            mem.press_time = input.click_time();
            mem.press_number = mem.presses;
            r.pressed = true;
            if sense.focusable {
                mem.set_focus(Some(id));
                mem.focus_claimed = true;
                mem.reveal_focus = false;
                r.has_focus = true;
            }
        }
        if r.hovered && input.secondary.pressed && sense.drag && mem.active.is_none() {
            // Drag widgets also take the secondary button (for fine adjustment)
            started = true;
            mem.active = Some(id);
            mem.active_secondary = true;
            mem.active_dragged = false;
            mem.drag_origin = pointer.unwrap_or_default();
            mem.active_rect = rect;
            mem.active_seen = true;
        }
        // A secondary press held on a drag widget is a drag once the pointer goes past the
        // threshold from where it was pressed (a slider's fine adjustment), in a frame it's held
        // or the one it's let go: then letting go isn't a click (no context menu). Held still,
        // it's a click as on any other widget
        if mem.active == Some(id) && mem.active_secondary
            && pointer.is_some_and(|p| (p - mem.drag_origin).length() > DRAG_THRESHOLD) {
                mem.active_dragged = true;
            }
        if r.hovered && input.secondary.released && !(mem.active == Some(id) && mem.active_secondary && mem.active_dragged) {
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
            if let (Some(p), Some(prev), false) = (pointer, self.ctx.prev_pointer, started)
                && sense.drag {
                    r.drag_delta = p - prev;
                }
            if input.primary.released {
                r.drag_released = true;
                // (Not a click when it was dragged away and brought back, or the drag cancelled)
                if r.hovered && !mem.active_dragged {
                    r.clicked = true;
                    // (Timed from press to press, as desktop toolkits count them: a release
                    // reaches a frame of its own or its press's by chance)
                    let now = mem.press_time;
                    // (Pressed again near where the first was, with no press between, and not
                    // after a clock gone back)
                    let (at, number) = (mem.drag_origin, mem.press_number);
                    let again = mem.last_click.is_some_and(|(lid, t, p, _, n)| lid == id && n + 1 == number && (0.0..MULTI_CLICK_TIME).contains(&(now - t)) && (at - p).length() < MULTI_CLICK_DISTANCE);
                    let count = match mem.last_click {
                        Some((_, _, _, n, _)) if again => n % 3 + 1,
                        _ => 1,
                    };
                    r.double_clicked = count == 2;
                    r.triple_clicked = count == 3;
                    mem.last_click = Some((id, now, at, count, number));
                }
            }
        }
        // Anything clicked shows the pointing hand while the pointer is on it (a widget wanting another, such as a
        // text field's caret, sets its own after this)
        if r.hovered && r.enabled && sense.click && !sense.drag && !sense.focusable && !blocked {
            self.ctx.output.cursor = CursorIcon::PointingHand;
        }
        r
    }

    /// Whether widget `id` is held (or let go this frame) with the secondary button, dragged
    /// past the threshold: letting go of it is no right click.
    pub(crate) fn secondary_dragged(&self, id: Id) -> bool {
        let mem = &self.ctx.memory;
        mem.active == Some(id) && mem.active_secondary && mem.active_dragged
    }

    /// Whether the primary press held on the widget of `r` became a drag: the pointer went
    /// past `DRAG_THRESHOLD` from where it was pressed, in a frame it was held or the frame it
    /// was let go, wherever it is now. Called each of those frames. The first time, it's marked
    /// dragged (`active_dragged`), so letting go isn't a click; let go in the frame it went
    /// past, the click interact counted is taken back, nor is it the first of a double click.
    pub(crate) fn press_dragged(&mut self, r: &mut Response) -> bool {
        let mem = &mut self.ctx.memory;
        if !r.primary_held() || mem.active != Some(r.id) {
            return false;
        }
        if self.ctx.input.pointer.is_some_and(|p| (p - mem.drag_origin).length() > DRAG_THRESHOLD) {
            mem.active_dragged = true;
        }
        if mem.active_dragged && r.drag_released {
            r.clicked = false;
            r.double_clicked = false;
            r.triple_clicked = false;
            mem.last_click = None;
        }
        mem.active_dragged
    }

    /// Widget `id` at `rect` placed in the Tab order. One out of view that no scroll area can
    /// bring into view is passed over by Tab; one Tab or a screen reader just focused is
    /// scrolled into view.
    pub(crate) fn tab_stop(&mut self, id: Id, rect: Rect) {
        let hidden = self.hidden(rect);
        let revealable = self.revealable(rect);
        // (A link's stop: drawn in a toast, a screen reader may reach it over a modal dialog)
        if self.on_top() {
            self.ctx.memory.on_top.insert(id);
        }
        let mem = &mut self.ctx.memory;
        mem.focus_order.push((id, self.focus_scope));
        mem.focusable_now.insert(id);
        if hidden && !revealable {
            mem.hidden_stops.insert(id);
        }
        if mem.focus == Some(id) {
            mem.focus_drawn = Some(crate::context::FocusDrawn { id, rect, clip: self.clip, sized: rect.is_positive() });
        }
        if mem.focus == Some(id) && mem.reveal_focus {
            mem.reveal_focus = false;
            if revealable {
                self.reveal(rect);
            }
        }
    }

    // A scroll request (`scroll_to_rect`: focus revealed here, a tree's row or a dropdown's
    // option moved to with a key) is taken by the innermost scroll area round the widget asking,
    // which scrolls it into what can be seen of it (not its whole view: an area taller than the
    // window, or partly scrolled out of the one round it) as far as it can, and asks the area
    // round it for the rest, in the same popup or dialog: a popup, a dialog (a modal one
    // included) and a toast drop a request made in them that no scroll area of their own took,
    // so nothing it opened over scrolls (`popup_ui`, `popup_area_at`), and a request from in a modal dialog never
    // scrolls what's behind it. Nothing behind an open modal dialog scrolls, whoever asks (the
    // app's own `scroll_to_rect` there included): a scroll area behind it takes the request and
    // drops it. A request no scroll area takes is dropped at the frame's end.

    /// Whether a scroll area this UI is in can scroll `rect` into view: they scroll up and
    /// down, so one beside what can be seen stays out of it, as does one cut off by a clip
    /// that isn't a scroll area's (a pane shut to nothing, a table's column scrolled aside).
    pub(crate) fn revealable(&self, rect: Rect) -> bool {
        self.scroll_view.is_some_and(|v| {
            let (left, right) = (self.clip.min.x.max(v.min.x), self.clip.max.x.min(v.max.x));
            rect.min.x < right && rect.max.x > left && rect.min.y <= v.max.y && rect.max.y >= v.min.y && v.min.y < v.max.y
        })
    }

    /// Scrolls the scroll areas this UI is in to show `rect`, when it isn't all in sight (in
    /// this UI's clip, in the window: what every area round it, and the window, shows; a
    /// dialog's or a popup's clip is everything).
    fn reveal(&mut self, rect: Rect) {
        let seen = self.seen_clip();
        let shown = rect.min.y >= seen.min.y && rect.max.y <= seen.max.y;
        if !shown {
            self.scroll_to_rect(rect);
            // (The area scrolls after drawing what's in it: drawn again where it moved to)
            self.ctx.output.needs_repaint = true;
        }
    }

    /// Where the focused widget was drawn so far this frame, taken before drawing what an area
    /// that may scroll after drawing it holds: given back to `focus_scrolled` after.
    pub(crate) fn focus_drawn_before(&mut self) -> Option<crate::context::FocusDrawn> {
        self.ctx.memory.focus_drawn.take()
    }

    /// An area whose content was drawn seen in `clip` moved it by `d` after drawing it (the
    /// wheel, its scrollbar, a scroll request): the focused widget, when drawn in it, is in sight
    /// where it moved to, not where it was drawn (2026-12-03: in sight as drawn, a scrolling
    /// dialog that grew pulled it back into view, undoing the wheel). `before` is what
    /// `focus_drawn_before` took.
    pub(crate) fn focus_scrolled(&mut self, before: Option<crate::context::FocusDrawn>, d: Vec2, clip: Rect) {
        let mem = &mut self.ctx.memory;
        let Some(f) = mem.focus_drawn.as_mut() else {
            mem.focus_drawn = before;
            return;
        };
        if f.sized {
            // (Seen in no clip of its own inside the area, all of it moves into what the area
            // shows; else only what was seen of it, its own clip moving with it)
            let seen = if f.clip == clip { f.rect } else { f.rect.intersect(&f.clip) };
            f.rect = seen.translate(d);
            f.clip = clip;
        }
    }

    /// Whether none of `rect` is in view in this UI (a rect with no size is never out of view).
    pub(crate) fn hidden(&self, rect: Rect) -> bool {
        rect.is_positive() && !rect.intersect(&self.clip).is_positive()
    }

    /// Whether keys may press a widget at `rect` placed here: it's in view, and this UI takes
    /// keys (`takes_keys`).
    pub(crate) fn keys_reach(&self, rect: Rect) -> bool {
        self.takes_keys() && !self.hidden(rect)
    }

    // --- The input gate ----------------------------------------------------------------
    //
    // Every key, character, paste and screen reader's request a widget acts on is taken through
    // these, never from `Context` or `input.events` directly: they give nothing to a disabled UI,
    // or to one behind an open modal dialog, so no handler can forget to check (a menu bar behind
    // a dialog opening on F10, a field focused behind one copying on Ctrl+C). `Context`'s own
    // `consume_key` and `consume_shortcut` are for an app's shortcuts outside any UI.

    /// Whether keys, typing and a screen reader's requests reach widgets placed here: this UI is
    /// enabled, and no modal dialog is open or this is in the open one.
    pub fn takes_keys(&self) -> bool {
        self.enabled && !self.behind_modal()
    }

    /// Whether what's placed here is in a popup put over everything, an open modal dialog
    /// included (toasts).
    fn on_top(&self) -> bool {
        self.layer != LayerId::Background && self.ctx.painter.in_top_area()
    }

    /// Notes the focus scope widget `id` is placed in, and whether it's on top (`on_top`): a
    /// screen reader's requests reach it while a modal dialog is open only when it's in the
    /// dialog's scope or on top.
    fn note_scope(&mut self, id: Id) {
        if let Some(s) = self.focus_scope {
            self.ctx.memory.scopes.insert(id, s);
        }
        if self.on_top() {
            self.ctx.memory.on_top.insert(id);
        }
    }

    /// Whether a modal dialog is open and this isn't in it (or in a dialog drawn in it), nor in
    /// a popup over it (toasts).
    pub(crate) fn behind_modal(&self) -> bool {
        if self.on_top() {
            return false;
        }
        let m = &self.ctx.memory;
        // (Last frame's dialog first: one open is drawn after what's behind it)
        let modal = m.modal_scope_prev.or(m.modal_scope);
        modal.is_some_and(|modal| !self.focus_scope.is_some_and(|s| m.in_scope(s, modal)))
    }

    /// Whether `key` was pressed this frame, whatever modifiers are held; the press is taken.
    /// Never while this UI doesn't take keys (`takes_keys`).
    pub fn consume_key(&mut self, key: Key) -> bool {
        self.takes_keys() && self.ctx.consume_key(key)
    }

    /// Whether `key` was pressed with no command, Ctrl or Alt held (Shift may be); the press is
    /// taken. Never while this UI doesn't take keys.
    pub fn consume_plain_key(&mut self, key: Key) -> bool {
        self.takes_keys() && self.ctx.consume_plain_key(key)
    }

    /// A screen reader's request for widget `id` this frame matching `want`, taken; never while
    /// this UI doesn't take keys.
    pub(crate) fn take_access_request(&mut self, id: Id, want: impl Fn(&AccessAction) -> bool) -> Option<AccessAction> {
        if !self.takes_keys() {
            return None;
        }
        self.ctx.take_access_request(id, want)
    }

    /// The first of this frame's input events `want` picks (a character typed, Alt tapped),
    /// taken; never while this UI doesn't take keys.
    pub(crate) fn take_event(&mut self, want: impl Fn(&InputEvent) -> bool) -> Option<InputEvent> {
        if !self.takes_keys() {
            return None;
        }
        let i = self.ctx.input.events.iter().position(want)?;
        Some(self.ctx.input.events.remove(i))
    }

    /// Every one of this frame's input events, taken for a widget to use what it will of them
    /// and give the rest back (`give_back_events`); none while this UI doesn't take keys.
    pub(crate) fn take_events(&mut self) -> Vec<InputEvent> {
        if !self.takes_keys() {
            return Vec::new();
        }
        std::mem::take(&mut self.ctx.input.events)
    }

    /// Events taken with `take_events` that weren't used, back for other widgets.
    pub(crate) fn give_back_events(&mut self, mut events: Vec<InputEvent>) {
        events.append(&mut self.ctx.input.events);
        self.ctx.input.events = events;
    }

    /// This frame's input events, read without taking them (letters typed for type-ahead);
    /// none while this UI doesn't take keys.
    pub(crate) fn events(&self) -> &[InputEvent] {
        if !self.takes_keys() {
            return &[];
        }
        &self.ctx.input.events
    }

    /// A screen reader's request to scroll widget `id` into view, taken. Seeing isn't acting,
    /// so a disabled UI takes it too; one behind an open modal dialog doesn't.
    pub(crate) fn take_scroll_into_view(&mut self, id: Id) -> bool {
        !self.behind_modal() && self.ctx.take_access_request(id, |a| matches!(a, AccessAction::ScrollIntoView)).is_some()
    }

    // The wheel is the pointer's: it scrolls what the pointer reaches (`pointer_over`), and a
    // disabled widget still scrolls to be read. Nothing behind an open modal dialog scrolls,
    // whether or not the dialog's backdrop was drawn over it yet.

    /// This frame's wheel when the pointer reaches `rect` from this UI (zero otherwise, and
    /// behind an open modal dialog), read without taking it.
    pub(crate) fn wheel_over(&self, rect: Rect) -> Vec2 {
        if self.behind_modal() || !self.pointer_over(rect) {
            return Vec2::ZERO;
        }
        self.ctx.input.wheel
    }

    /// The wheel's sideways turn over `rect` (`wheel_over`), taken so nothing around it
    /// scrolls too.
    pub(crate) fn take_wheel_x(&mut self, rect: Rect) -> f32 {
        let x = self.wheel_over(rect).x;
        if x != 0.0 {
            self.ctx.input.wheel.x = 0.0;
        }
        x
    }

    /// The wheel's turn up or down over `rect` (`wheel_over`), taken.
    pub(crate) fn take_wheel_y(&mut self, rect: Rect) -> f32 {
        let y = self.wheel_over(rect).y;
        if y != 0.0 {
            self.ctx.input.wheel.y = 0.0;
        }
        y
    }

    /// The popup this UI draws in (None: the window, under every popup).
    pub(crate) fn current_area(&self) -> Option<Id> {
        if self.layer == LayerId::Background {
            return None;
        }
        self.ctx.painter.current_area().map(|(_, id)| id)
    }

    /// Whether the pointer is over `rect` and can reach it from this UI: inside its clip, not
    /// under a popup drawn over it, and not behind an open modal dialog.
    pub fn pointer_over(&self, rect: Rect) -> bool {
        !self.behind_modal() && self.ctx.input.pointer.is_some_and(|p| rect.contains(p) && self.clip.contains(p) && !self.ctx.pointer_blocked(p, self.current_area()))
    }

    // --- Accessibility and the keyboard ----------------------------------------------

    /// The accessibility node of the widget `r` (added under this UI's current parent node),
    /// with its role, label and state from the response. Widgets call it as they're drawn;
    /// set more on what it returns (a value, toggled, expanded).
    pub fn access(&mut self, r: &Response, role: Role, label: &str) -> &mut AccessNode {
        let offscreen = !r.rect.intersect(&self.clip).is_positive() && r.rect.is_positive();
        let focusable = self.ctx.memory.focusable_now.contains(&r.id);
        let clickable = self.ctx.memory.clickable_now.contains(&r.id);
        // In a scroll area: a screen reader may ask to see it (scrolled to as it's drawn, the
        // frame after the request), unless it's behind an open modal dialog
        let revealable = self.revealable(r.rect) && !self.behind_modal();
        if revealable {
            self.ctx.memory.revealable.insert(r.id);
            if self.ctx.memory.reveal_asked == Some(r.id) {
                self.ctx.memory.reveal_asked = None;
                self.reveal(r.rect);
            }
        }
        self.note_scope(r.id);
        let n = self.ctx.access.node(r.id, self.access_parent, role, r.rect);
        if !label.is_empty() {
            n.label = label.to_string();
        }
        n.disabled = !r.enabled;
        n.focusable |= focusable;
        n.clickable |= clickable;
        n.offscreen = offscreen;
        n.scrolls_into_view |= revealable;
        n
    }

    /// An accessibility node for `id` at `rect` with no response of its own (a group, a
    /// region), under this UI's current parent node.
    pub fn access_node(&mut self, id: Id, rect: Rect, role: Role, label: &str) -> &mut AccessNode {
        self.note_scope(id);
        let n = self.ctx.access.node(id, self.access_parent, role, rect);
        if !label.is_empty() {
            n.label = label.to_string();
        }
        n
    }

    /// Sets the rect of accessibility node `id` (one made before its size was known).
    pub fn set_access_rect(&mut self, id: Id, rect: Rect) {
        if let Some(n) = self.ctx.access.get_mut(id) {
            n.rect = rect;
        }
    }

    /// The accessibility node made for `id` this frame, to change.
    pub fn access_get(&mut self, id: Id) -> Option<&mut AccessNode> {
        self.ctx.access.get_mut(id)
    }

    /// Runs `f` with the widgets it places hanging under accessibility node `parent` (one made
    /// with `access` or `access_node`).
    pub fn with_access_parent<R>(&mut self, parent: Id, f: impl FnOnce(&mut Ui) -> R) -> R {
        let saved = self.access_parent;
        self.access_parent = parent;
        let r = f(self);
        self.access_parent = saved;
        r
    }

    /// Runs `f` with its widgets in focus scope `scope`: while `Memory::modal_scope` is that
    /// scope (a modal dialog sets it each frame it's open), Tab stays among them.
    pub fn focus_scope<R>(&mut self, scope: Id, f: impl FnOnce(&mut Ui) -> R) -> R {
        let saved = self.focus_scope;
        self.focus_scope = Some(scope);
        let r = f(self);
        self.focus_scope = saved;
        r
    }

    /// Makes `scope` modal this frame: Tab stays among widgets placed in `focus_scope(scope, ..)`.
    pub fn set_modal_scope(&mut self, scope: Id) {
        self.ctx.memory.modal_scope = Some(scope);
    }

    /// Whether `key` was pressed with exactly `modifiers` held this frame (Ctrl+S is
    /// `shortcut(Modifiers::COMMAND, Key::S)`); the press is taken, so nothing else acts on it.
    /// Never while this UI doesn't take keys (`takes_keys`): behind an open modal dialog, or
    /// disabled.
    pub fn shortcut(&mut self, modifiers: Modifiers, key: Key) -> bool {
        self.takes_keys() && self.ctx.consume_shortcut(modifiers, key)
    }

    /// Whether action `id` of the context's keymap (`Context::keymap`) was pressed this frame: its key, or a chord's
    /// second key while its first waits; the press is taken. A chord's first key is taken too, starting the chord.
    /// Never while this UI doesn't take keys.
    pub fn action(&mut self, id: &str) -> bool {
        if !self.takes_keys() {
            return false;
        }
        let mods = self.ctx.input.modifiers;
        let now = self.ctx.input.time;
        let mut i = 0;
        while i < self.ctx.input.events.len() {
            if let InputEvent::Key(key) = self.ctx.input.events[i]
                && let Some(done) = self.ctx.keymap.pressed(id, mods, key, now)
            {
                self.ctx.input.events.remove(i);
                if done {
                    return true;
                }
                continue;
            }
            i += 1;
        }
        false
    }

    /// Whether `key` was pressed this frame (whatever modifiers are held), without taking it;
    /// never while this UI doesn't take keys.
    pub fn key_pressed(&self, key: Key) -> bool {
        self.takes_keys() && self.ctx.input.events.contains(&InputEvent::Key(key))
    }

    /// Files dropped onto the window this frame (`InputEvent::Dropped`) and let go over `rect`,
    /// within what's shown of this UI; taken, so nothing else gets them. Never while this UI
    /// doesn't take keys (behind an open modal dialog, or disabled).
    pub fn take_dropped_files(&mut self, rect: Rect) -> Vec<std::path::PathBuf> {
        let shown = rect.intersect(&self.clip_rect());
        self.take_dropped(|at| at.is_some_and(|p| shown.contains(p)))
    }

    /// Files dropped onto the window this frame that nothing took, wherever they were let go
    /// (or with no place known); taken.
    pub fn take_dropped_files_anywhere(&mut self) -> Vec<std::path::PathBuf> {
        self.take_dropped(|_| true)
    }

    fn take_dropped(&mut self, over: impl Fn(Option<Vec2>) -> bool) -> Vec<std::path::PathBuf> {
        if !self.takes_keys() {
            return Vec::new();
        }
        let mut out = Vec::new();
        self.ctx.input.events.retain_mut(|e| match e {
            InputEvent::Dropped { files, at } if over(*at) => {
                out.append(files);
                false
            }
            _ => true,
        });
        out
    }

    /// The modifiers held this frame.
    pub fn modifiers(&self) -> Modifiers {
        self.ctx.input.modifiers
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

    /// Runs `f`, then draws what it drew (in the window, not its popups) at `opacity` (0 to 1) and scaled by `scale`
    /// about the middle of this UI's region: a page fading out or in as it changes, as a web page's `opacity` and
    /// `transform: scale()` do. Where widgets react to the pointer is left as laid out.
    pub fn faded<R>(&mut self, opacity: f32, scale: f32, f: impl FnOnce(&mut Ui) -> R) -> R {
        let mark = self.ctx.painter.background_len();
        let centre = self.layout.max_rect.center();
        let out = f(self);
        if opacity < 1.0 || scale != 1.0 {
            self.ctx.painter.fade_since(mark, centre, opacity, scale);
        }
        out
    }
    pub fn paint_stroke(&mut self, r: Rect, color: Color, radius: f32, width: f32) {
        self.ctx.painter.rect_stroke(self.layer, self.clip, r, color, radius, width);
    }
    /// `r`'s outline `width` wide, in dashes (a place something can be dropped). A rectangle
    /// `width` × 2 tall (or wide) is a dashed line.
    pub fn paint_dashed_stroke(&mut self, r: Rect, color: Color, radius: f32, width: f32) {
        self.ctx.painter.box_corners(self.layer, self.clip, r, color, [radius; 4], width, true);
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
    /// Text turned `radians` clockwise round `pos`, its top left (see `Painter::text_turned`).
    pub fn paint_galley_turned(&mut self, pos: Vec2, galley: &Galley, color: Color, radians: f32) {
        self.ctx.painter.text_turned(self.layer, self.clip, pos, galley, color, radians);
    }
    /// Rich text (`Fonts::layout_spans`) at `pos`, each span in its colours (see
    /// `Painter::rich_text`).
    pub fn paint_rich_galley(&mut self, pos: Vec2, galley: &Galley, colors: &[crate::paint::SpanColors]) {
        self.ctx.painter.rich_text(self.layer, self.clip, pos, galley, colors);
    }
    pub fn layout_text(&mut self, text: &str, size: f32, wrap: Option<f32>) -> Galley {
        self.ctx.fonts.layout(text, FontId::DEFAULT, size, wrap)
    }
    /// A heading's text laid out as `heading` draws it: in the theme's heading font and size,
    /// and in capitals when the theme asks for them.
    pub fn layout_heading(&mut self, text: &str) -> Galley {
        let size = self.ctx.theme.heading_size;
        self.layout_titled(text, size)
    }

    /// `text` laid out as headings and panel titles are, at `size`: in the theme's heading font,
    /// in capitals when it asks for them, its letters spaced out by its `heading_spacing`.
    pub(crate) fn layout_titled(&mut self, text: &str, size: f32) -> Galley {
        let (font, caps, spacing) = (self.ctx.theme.heading_font.unwrap_or(FontId::DEFAULT), self.ctx.theme.heading_caps, self.ctx.theme.heading_spacing);
        let shown = if caps { std::borrow::Cow::Owned(text.to_uppercase()) } else { std::borrow::Cow::Borrowed(text) };
        let style = crate::text::SpanStyle { letter_spacing: spacing * size, ..crate::text::SpanStyle::new(font, size) };
        self.ctx.fonts.layout_spans(&[(&shown, style)], None)
    }
    /// A window's or page's background: the panel colour, the theme's texture over it (each
    /// piece of confetti in one of its colours), and its glows over that, fading out from beyond
    /// its corners. See-through glass segments drawn on it show it blurred.
    pub fn paint_background(&mut self, r: Rect) {
        self.paint_rect(r, self.ctx.theme.panel_bg, 0.0);
        let theme = &self.ctx.theme;
        let quads: Vec<_> = crate::look::texture_quads(r, 0.0, 0.0, theme).into_iter().chain(crate::look::glow_quads(r, r, 0.0, theme)).collect();
        // (Clipped to the page: a glow reaches far past it)
        let clip = self.clip.intersect(&r);
        for q in quads {
            self.ctx.painter.quad(self.layer, clip, crate::paint::TextureId::FONT, q);
        }
        self.ctx.page = Some(r);
    }
    /// `text` on one line no wider than `max_width`: cut short and ended with "…" when it's wider (and whether it was),
    /// as text is where it can't wrap, never running past what holds it.
    pub fn layout_text_fitted(&mut self, text: &str, size: f32, max_width: f32) -> (Galley, bool) {
        self.layout_text_fitted_in(text, FontId::DEFAULT, size, max_width)
    }

    /// `layout_text_fitted` in font `font`.
    pub fn layout_text_fitted_in(&mut self, text: &str, font: FontId, size: f32, max_width: f32) -> (Galley, bool) {
        let fonts = &mut self.ctx.fonts;
        let whole = fonts.layout(text, font, size, None);
        if whole.size.x <= max_width + 0.5 || !max_width.is_finite() {
            return (whole, false);
        }
        let ends: Vec<usize> = text.char_indices().map(|(i, _)| i).skip(1).chain(std::iter::once(text.len())).collect();
        let cut = |n: usize| format!("{}…", text[..if n == 0 { 0 } else { ends[n - 1] }].trim_end());
        // The most characters that fit with the ellipsis
        let (mut lo, mut hi) = (0usize, ends.len());
        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            if fonts.layout(&cut(mid), font, size, None).size.x <= max_width + 0.5 { lo = mid } else { hi = mid - 1 }
        }
        (fonts.layout(&cut(lo), font, size, None), true)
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

    /// Two text fields in a row that wraps are each wide enough to use, the second on a row of its own; in a row that
    /// doesn't wrap, and beside something short, a field takes the rest of the row.
    #[test]
    fn a_field_after_one_that_filled_a_wrapping_row_goes_on_the_next() {
        use crate::access::Role;
        let mut h = crate::Harness::new_state(|ui, texts: &mut [String; 3]| {
            let [first, second, third] = texts;
            ui.horizontal_wrapped(|ui| {
                ui.text_edit(first, "Suite");
                ui.text_edit(second, "Filter");
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("Name");
                ui.text_edit(third, "Beside");
            });
        }, Default::default());
        h.set_size(vec2(400.0, 300.0)).step();
        let rect = |label: &str| h.get(Role::TextInput, label).rect;
        let (first, second, beside) = (rect("Suite"), rect("Filter"), rect("Beside"));
        assert!(second.width() == first.width() && second.min.y >= first.max.y, "{first:?} {second:?}");
        let name = h.get(Role::Label, "Name").rect;
        assert!(beside.min.x > name.max.x && beside.min.y < name.max.y && beside.width() > 200.0, "{name:?} {beside:?}");
        h.click(Role::TextInput, "Filter").type_text("checkout");
        assert_eq!(h.state()[1], "checkout");
    }

    #[test]
    fn tab_into_a_scroll_area_past_a_dialogs_window_keeps_focus_in_the_window() {
        use crate::access::Role;
        use crate::input::Key;
        // The same area in a dialog and in the window, reaching below the window's bottom
        let area = |ui: &mut Ui| {
            ui.scroll_area("sa", 500.0, |ui| {
                for i in 0..60 {
                    ui.button(&format!("r{i}"));
                }
            });
        };
        for in_dialog in [true, false] {
            let mut h = crate::harness::Harness::new_state(
                move |ui, open: &mut bool| {
                    if in_dialog {
                        ui.button("Behind");
                        ui.dialog(open, "List", area);
                    } else {
                        ui.add_space(56.0);
                        area(ui);
                    }
                },
                true,
            );
            h.set_size(vec2(400.0, 300.0));
            h.steps(3);
            h.focus(Role::Button, "r0");
            h.steps(2);
            for _ in 0..25 {
                h.press(Key::Tab);
                h.steps(3);
                let f = h.focused().expect("focus");
                assert!(f.rect.min.y >= -0.5 && f.rect.max.y <= 300.5, "{} in the window, in a dialog {in_dialog}: {:?}", f.label, f.rect);
            }
        }
    }

    /// Files dropped go to the area they were let go over (taken once), and the rest to whoever
    /// takes them anywhere; none reach an area behind an open modal dialog.
    #[test]
    fn dropped_files_go_to_the_area_they_were_let_go_over() {
        use crate::harness::Harness;
        #[derive(Default)]
        struct S {
            top: Vec<std::path::PathBuf>,
            again: Vec<std::path::PathBuf>,
            anywhere: Vec<std::path::PathBuf>,
            modal: bool,
        }
        let mut h = Harness::new_state(
            |ui, s: &mut S| {
                let top = Rect::from_min_size(vec2(0.0, 0.0), vec2(200.0, 100.0));
                s.top.extend(ui.take_dropped_files(top));
                s.again.extend(ui.take_dropped_files(top));
                if s.modal {
                    let mut open = true;
                    ui.dialog(&mut open, "Asking", |ui| {
                        ui.label("Here");
                    });
                }
                s.anywhere.extend(ui.take_dropped_files_anywhere());
            },
            S::default(),
        );
        h.set_size(vec2(400.0, 400.0)).step();
        h.drop_files(&["/a.png".into()], Some(vec2(50.0, 50.0)));
        h.drop_files(&["/b.webm".into()], Some(vec2(50.0, 300.0)));
        h.drop_files(&["/c.txt".into()], None);
        assert_eq!(h.state().top, vec![std::path::PathBuf::from("/a.png")]);
        assert!(h.state().again.is_empty(), "taken once");
        assert_eq!(h.state().anywhere, vec![std::path::PathBuf::from("/b.webm"), std::path::PathBuf::from("/c.txt")]);
        h.state_mut().modal = true;
        h.step();
        h.drop_files(&["/d.png".into()], Some(vec2(50.0, 50.0)));
        assert_eq!(h.state().top.len(), 1, "not behind the dialog");
    }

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

    /// Space added after a child layout's last widget is part of the child: a markdown table cell's padding under its
    /// text was left out, so its row ended at the text (2026-12-11).
    #[test]
    fn space_at_the_end_of_a_child_layout_is_part_of_it() {
        let mut ctx = Context::new();
        ctx.begin_frame(UiInput::default());
        let mut ui = ctx.ui(Rect::from_min_size(Vec2::ZERO, vec2(200.0, 400.0)), "t");
        let gap = ui.theme().item_spacing.y;
        let (_, column) = ui.scope(Direction::Vertical, 100.0, |ui| {
            ui.allocate(vec2(50.0, 20.0));
            ui.add_space(6.0);
        });
        assert_eq!(column.height(), 20.0 + gap + 6.0);
        let (_, row) = ui.scope(Direction::Horizontal { wrap: false }, 200.0, |ui| {
            ui.allocate(vec2(30.0, 12.0));
            ui.add_space(9.0);
        });
        assert_eq!(row.width(), 30.0 + ui.theme().item_spacing.x + 9.0);
        // (Space taken back, as a negative one, never makes a child smaller than what it holds)
        let (_, back) = ui.scope(Direction::Vertical, 100.0, |ui| {
            ui.allocate(vec2(50.0, 20.0));
            ui.add_space(-gap);
        });
        assert_eq!(back.height(), 20.0);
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
    fn a_click_stays_with_its_widget_when_something_drawn_before_it_changes_its_id() {
        let mut ctx = Context::new();
        let other = Rect::from_min_size(vec2(10.0, 100.0), vec2(50.0, 20.0));
        let r = Rect::from_min_size(vec2(10.0, 10.0), vec2(50.0, 20.0));
        let (mut clicked, mut other_clicked) = (false, false);
        // Pressed on it
        frame(&mut ctx, vec2(20.0, 15.0), true, false, |ui| {
            let id = ui.next_id();
            clicked |= ui.interact(r, id, Sense::CLICK).clicked;
            let id = ui.next_id();
            other_clicked |= ui.interact(other, id, Sense::CLICK).clicked;
        });
        // Let go on it, with another button now drawn before it under the id it had (a picture or line come in)
        frame(&mut ctx, vec2(20.0, 15.0), false, true, |ui| {
            let id = ui.next_id();
            other_clicked |= ui.interact(other, id, Sense::CLICK).clicked;
            let id = ui.next_id();
            clicked |= ui.interact(r, id, Sense::CLICK).clicked;
        });
        assert!(clicked, "the widget pressed is clicked");
        assert!(!other_clicked);
        // Pressed on it, then let go where another widget was drawn in its place: nothing moves the press there
        let (mut clicked, mut moved) = (false, false);
        let elsewhere = Rect::from_min_size(vec2(10.0, 200.0), vec2(50.0, 20.0));
        frame(&mut ctx, vec2(20.0, 15.0), true, false, |ui| {
            let id = ui.next_id();
            clicked |= ui.interact(r, id, Sense::CLICK).clicked;
        });
        frame(&mut ctx, vec2(20.0, 15.0), false, true, |ui| {
            let id = ui.make_id("in its place");
            moved |= ui.interact(Rect::from_min_size(vec2(10.0, 10.0), vec2(80.0, 20.0)), id, Sense::CLICK).clicked;
            let id = ui.next_id();
            clicked |= ui.interact(elsewhere, id, Sense::CLICK).clicked;
        });
        assert!(!clicked && !moved, "a widget of another size where it was is another widget");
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
    fn a_click_after_the_clock_went_back_is_no_double_click() {
        let mut ctx = Context::new();
        let r = Rect::from_min_size(vec2(10.0, 10.0), vec2(50.0, 20.0));
        let click = |ctx: &mut Context, time: f64| {
            let mut double = false;
            for (pressed, released) in [(true, false), (false, true)] {
                let input = UiInput { time, pointer: Some(vec2(20.0, 15.0)), primary: ButtonState { down: pressed, pressed, released }, ..Default::default() };
                ctx.begin_frame(input);
                {
                    let mut ui = ctx.ui(Rect::from_min_size(Vec2::ZERO, vec2(300.0, 400.0)), "t");
                    let id = ui.next_id();
                    double |= ui.interact(r, id, Sense::CLICK).double_clicked;
                }
                ctx.end_frame();
            }
            double
        };
        assert!(!click(&mut ctx, 100.0));
        assert!(click(&mut ctx, 100.1), "two clicks in quick succession");
        assert!(!click(&mut ctx, 50.0), "a click a minute before the last, by the clock");
        assert!(click(&mut ctx, 50.1));
    }

    #[test]
    fn a_triple_click_is_one_double_click_then_a_triple() {
        // (2026-12-03 review: the third click of a quick three was a second double click, so a
        // list row or a file was opened twice)
        let mut ctx = Context::new();
        let r = Rect::from_min_size(vec2(10.0, 10.0), vec2(50.0, 20.0));
        let click = |ctx: &mut Context, time: f64| {
            let (mut double, mut triple) = (false, false);
            for (pressed, released) in [(true, false), (false, true)] {
                let input = UiInput { time: time + if released { 0.02 } else { 0.0 }, pointer: Some(vec2(20.0, 15.0)), primary: ButtonState { down: pressed, pressed, released }, ..Default::default() };
                ctx.begin_frame(input);
                {
                    let mut ui = ctx.ui(Rect::from_min_size(Vec2::ZERO, vec2(300.0, 400.0)), "t");
                    let id = ui.next_id();
                    let resp = ui.interact(r, id, Sense::CLICK);
                    double |= resp.double_clicked;
                    triple |= resp.triple_clicked;
                }
                ctx.end_frame();
            }
            (double, triple)
        };
        let clicks: Vec<_> = [100.0, 100.1, 100.2, 100.3, 100.4].into_iter().map(|t| click(&mut ctx, t)).collect();
        assert_eq!(clicks, [(false, false), (true, false), (false, true), (false, false), (true, false)], "single, double, triple, then counted again");
    }

    /// Clicks timed as an adapter gives them (`InputQueue::button_timed`), with frames taken
    /// at times between: a press and its release share a frame or reach two by chance, and
    /// a double click is counted from press to press either way.
    #[test]
    fn double_clicks_are_counted_press_to_press_however_frames_fall() {
        // (2026-12-03 review: a click was timed from its press when its release shared the
        // press's frame and from its release otherwise, so a quick double click was missed and
        // a slow one counted, by chance)
        use crate::input::{InputQueue, Modifiers};
        enum S {
            Take(f64),
            B(bool, f64),
        }
        use S::*;
        let run = |steps: &[S]| {
            let rect = Rect::from_min_size(Vec2::ZERO, vec2(300.0, 400.0));
            let r = Rect::from_min_size(vec2(10.0, 10.0), vec2(50.0, 20.0));
            let p = vec2(20.0, 15.0);
            let mut ctx = Context::new();
            let mut q = InputQueue::new();
            let mut held = UiInput { pointer: Some(p), ..Default::default() };
            let mut doubles = Vec::new();
            for s in steps {
                match *s {
                    B(down, t) => q.button_timed(true, down, Modifiers::NONE, Some(p), t),
                    Take(t) => {
                        held.time = t;
                        ctx.begin_frame(q.take(&mut held));
                        {
                            let mut ui = ctx.ui(rect, "t");
                            let id = ui.next_id();
                            let resp = ui.interact(r, id, Sense::CLICK);
                            if resp.clicked {
                                doubles.push(resp.double_clicked);
                            }
                        }
                        ctx.end_frame();
                    }
                }
            }
            doubles
        };
        // Presses 0.31 s apart: a double click, whether the first click's release shares its
        // press's frame or not, and the second's doesn't
        let quick = [Take(0.0), B(true, 0.05), B(false, 0.13), Take(0.15), B(true, 0.36), Take(0.37), B(false, 0.44), Take(0.45)];
        assert_eq!(run(&quick), [false, true], "the first click in one frame");
        let quick = [Take(0.0), B(true, 0.05), Take(0.06), B(false, 0.13), Take(0.15), B(true, 0.36), Take(0.37), B(false, 0.44), Take(0.45)];
        assert_eq!(run(&quick), [false, true], "the first click across two frames");
        // Presses 0.40 s apart: not a double click, though the first release and the second
        // click's frame are close
        let slow = [Take(0.0), B(true, 0.05), Take(0.06), B(false, 0.20), Take(0.21), B(true, 0.45), B(false, 0.60), Take(0.61)];
        assert_eq!(run(&slow), [false, false], "the second click in one frame");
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

    #[test]
    fn tab_scrolls_a_control_into_view_and_passes_over_one_nothing_can_show() {
        use crate::access::Role;
        use crate::harness::Harness;
        let mut h = crate::Harness::new_state(
            |ui, s: &mut u32| {
                ui.button("Top");
                ui.scroll_area("s", 60.0, |ui| {
                    ui.add_space(200.0);
                    if ui.button("Deep").clicked() {
                        *s += 1;
                    }
                });
                // Clipped by a pane that doesn't scroll
                let pane = Rect::from_min_size(vec2(0.0, 400.0), vec2(200.0, 10.0));
                let mut child = ui.child_ui_clipped(pane, Direction::Vertical);
                child.add_space(50.0);
                child.button("Hidden");
            },
            0,
        );
        let label = |h: &Harness<u32>| h.focused().map(|n| n.label).unwrap_or_default();
        assert!(h.get(Role::Button, "Deep").offscreen);
        h.press(Key::Tab).press(Key::Tab);
        assert_eq!(label(&h), "Deep");
        h.step();
        assert!(!h.get(Role::Button, "Deep").offscreen, "scrolled into view");
        h.press(Key::Enter);
        assert_eq!(*h.state(), 1);
        h.press(Key::Tab);
        assert_eq!(label(&h), "Top", "round, past the one out of view in a pane that doesn't scroll");
        h.hold(Modifiers::SHIFT).press(Key::Tab).hold(Modifiers::NONE);
        assert_eq!(label(&h), "Deep", "and back the same way");
    }

    #[test]
    fn enter_does_not_press_a_focused_button_scrolled_out_of_view() {
        use crate::access::Role;
        let mut h = crate::Harness::new_state(
            |ui, s: &mut u32| {
                ui.scroll_area("s", 60.0, |ui| {
                    if ui.button("First").clicked() {
                        *s += 1;
                    }
                    ui.add_space(300.0);
                    ui.label("End");
                });
            },
            0,
        );
        h.press(Key::Tab);
        let view = h.get(Role::ScrollView, "").rect;
        h.scroll_at(view.center(), vec2(0.0, -200.0));
        assert!(h.get(Role::Button, "First").offscreen);
        assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("First"));
        h.press(Key::Enter);
        assert_eq!(*h.state(), 0, "pressed only once it's in view");
    }

    #[test]
    fn a_widget_drawn_disabled_gives_up_focus() {
        use crate::access::Role;
        let mut h = crate::Harness::new_state(
            |ui, on: &mut bool| {
                ui.add_enabled(*on, |ui| ui.button("Save"));
            },
            true,
        );
        h.focus(Role::Button, "Save");
        assert!(h.focused().is_some());
        *h.state_mut() = false;
        h.step();
        assert!(h.ctx().focused().is_none());
        assert!(!h.output().wants_keyboard, "keys are the app's");
    }

    /// Widgets that read keys, with a modal dialog over them while `dialog`, and in a disabled
    /// UI while `disabled`.
    #[derive(Default)]
    struct Gated {
        dialog: bool,
        disabled: bool,
        quality: usize,
        split: f32,
        saved: u32,
        menu_opened: bool,
    }

    fn gated(ui: &mut Ui, s: &mut Gated) {
        ui.add_enabled(!s.disabled, |ui| {
            let opened = ui.menu_bar(|ui| ui.menu("File", |ui| ui.menu_item("Quit")));
            s.menu_opened |= opened.is_some();
            ui.combo("Quality", &mut s.quality, &["Low", "Medium", "High"]);
            ui.rich_label(&crate::RichText::new().text("Copy me").selectable(true));
            if ui.shortcut(Modifiers::COMMAND, Key::S) {
                s.saved += 1;
            }
            let opts = crate::widgets::SplitOptions::horizontal("Panes", 200.0).height(80.0);
            s.split = ui.split("panes", opts, |ui| ui.label("Left"), |ui| ui.label("Right")).size;
        });
        ui.dialog(&mut s.dialog, "Modal", |ui| {
            ui.label("In it");
        });
    }

    /// Each widget's keys, with focus put on it as the app might (behind a dialog, focus that
    /// is dropped only at the frame's end): whether any of them acted.
    fn try_every_key(h: &mut crate::Harness<'_, Gated>) {
        let focus = |h: &mut crate::Harness<'_, Gated>, role: Role, label: &str| {
            let id = h.get(role, label).id;
            h.ctx().request_focus(id);
        };
        focus(h, Role::ComboBox, "Quality");
        h.press(Key::Down);
        focus(h, Role::Splitter, "Panes");
        h.press(Key::Right);
        focus(h, Role::Document, "Copy me");
        h.shortcut(Modifiers::COMMAND, Key::A);
        focus(h, Role::Document, "Copy me");
        h.shortcut(Modifiers::COMMAND, Key::C);
        h.shortcut(Modifiers::COMMAND, Key::S);
        h.shortcut(Modifiers::NONE, Key::F10);
        h.events(vec![InputEvent::AltTapped], Modifiers::NONE);
        h.shortcut(Modifiers::ALT, Key::F);
    }

    #[test]
    fn keys_reach_no_widget_behind_an_open_modal_dialog_or_in_a_disabled_ui() {
        // Open, the keys work
        let mut h = crate::Harness::new_state(gated, Gated::default());
        let combo = h.get(Role::ComboBox, "Quality").id;
        h.ctx().request_focus(combo);
        h.press(Key::Down);
        assert_eq!(h.state().quality, 1);
        let doc = h.get(Role::Document, "Copy me").id;
        h.ctx().request_focus(doc);
        h.shortcut(Modifiers::COMMAND, Key::A).shortcut(Modifiers::COMMAND, Key::C);
        assert_eq!(h.take_copied().as_deref(), Some("Copy me"));
        h.shortcut(Modifiers::NONE, Key::F10);
        assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("File"), "F10 reaches the menu bar");
        h.shortcut(Modifiers::NONE, Key::Escape);
        // Behind a modal dialog, none of them do
        for (dialog, disabled) in [(true, false), (false, true)] {
            let mut h = crate::Harness::new_state(gated, Gated { dialog, disabled, ..Default::default() });
            h.step();
            let split = h.state().split;
            try_every_key(&mut h);
            let s = h.state();
            assert_eq!((s.quality, s.split, s.saved, s.menu_opened), (0, split, 0, false), "dialog {dialog}, disabled {disabled}");
            assert!(h.take_copied().is_none());
            assert_ne!(h.focused().map(|n| n.label).as_deref(), Some("File"), "the menu bar isn't reached");
        }
    }

    /// The widgets moved onto the input gate last, with a modal dialog over them while `dialog`
    /// and in a disabled UI while `disabled`.
    struct Converted {
        dialog: bool,
        disabled: bool,
        name: String,
        volume: f32,
        tab: usize,
        sel: crate::widgets::Selection,
        sort: Option<crate::widgets::TableSort>,
        table_sel: crate::widgets::Selection,
        resized: bool,
        grid: crate::widgets::TerminalGrid,
        term: crate::widgets::TerminalViewState,
        term_input: usize,
        term_scrolled: i32,
        code: crate::widgets::CodeEditor,
    }

    fn converted(dialog: bool, disabled: bool) -> Converted {
        Converted {
            dialog,
            disabled,
            name: String::new(),
            volume: 50.0,
            tab: 0,
            sel: crate::widgets::Selection::new(),
            sort: None,
            table_sel: crate::widgets::Selection::new(),
            resized: false,
            grid: crate::widgets::TerminalGrid::new(20, 3),
            term: crate::widgets::TerminalViewState::default(),
            term_input: 0,
            term_scrolled: 0,
            code: crate::widgets::CodeEditor::new("fn main() {}"),
        }
    }

    fn converted_app(ui: &mut Ui, s: &mut Converted) {
        ui.add_enabled(!s.disabled, |ui| {
            ui.text_edit(&mut s.name, "Name");
            ui.slider(&mut s.volume, 0.0..=100.0, "Volume");
            ui.tab_bar("tabs", &mut s.tab, &["One", "Two"], crate::widgets::TabBarOptions::default());
            ui.virtual_list("files", crate::widgets::ListOptions::new("Files", 5).height(60.0), &mut s.sel, |ui, row| {
                ui.label(&format!("Row {}", row.index));
            });
            ui.tree("tree", "Tree", |ui| {
                ui.tree_node("dir", "dir", false, true, false, |ui| {
                    ui.tree_node("inner", "inner", false, false, false, |_| {});
                });
            });
            ui.collapsing("More", false, |ui| ui.label("Hidden body"));
            let cols = [crate::widgets::Column::new("name", "Name", 200.0)];
            s.resized |= ui.table("table", crate::widgets::ListOptions::new("Table", 2).height(60.0), &cols, &mut s.sort, &mut s.table_sel, |ui, _| {
                ui.label("cell");
            }).resized;
            let rect = ui.allocate(vec2(300.0, 60.0));
            let id = ui.make_id("terminal");
            let r = ui.terminal_at(rect, id, &s.grid, &mut s.term);
            s.term_input += r.input.len();
            s.term_scrolled += r.scroll_lines;
            let rect = ui.allocate(vec2(300.0, 60.0));
            let id = ui.make_id("code");
            ui.code_editor_at(rect, id, &mut s.code);
            ui.scroll_area("scroll", 40.0, |ui| {
                for i in 0..20 {
                    ui.label(&format!("Line {i}"));
                }
            });
        });
        ui.dialog(&mut s.dialog, "Modal", |ui| {
            ui.label("In it");
        });
    }

    /// Every key, typed letter and screen reader's request the converted widgets act on, and
    /// the wheel over the terminal (focus put on each as the app might: behind a dialog, focus
    /// that is dropped only at the frame's end).
    fn try_converted(h: &mut crate::Harness<'_, Converted>) {
        let focus = |h: &mut crate::Harness<'_, Converted>, role: Role, label: &str| {
            let id = h.get(role, label).id;
            h.ctx().request_focus(id);
        };
        focus(h, Role::TextInput, "Name");
        h.type_text("x");
        focus(h, Role::TextInput, "Name");
        h.paste("y");
        h.request(Role::TextInput, "Name", AccessAction::SetValue("z".into()));
        focus(h, Role::Slider, "Volume");
        h.press(Key::Right);
        h.request(Role::Slider, "Volume", AccessAction::Increment);
        focus(h, Role::Tab, "One");
        h.press(Key::Right);
        focus(h, Role::ListBox, "Files");
        h.press(Key::Down);
        h.request(Role::ListBoxOption, "Row 2", AccessAction::Click);
        h.request(Role::TreeItem, "dir", AccessAction::Expand);
        h.request(Role::Button, "More", AccessAction::Expand);
        h.request(Role::Splitter, "Resize Name", AccessAction::Increment);
        focus(h, Role::Terminal, "Terminal");
        h.type_text("t");
        let term = h.get(Role::Terminal, "Terminal").rect.center();
        h.scroll_at(term, vec2(0.0, 200.0));
        focus(h, Role::Code, "Code");
        h.type_text("c");
    }

    /// Navigation keys pressed with Alt, or with Ctrl or Command, are the app's shortcuts
    /// (Alt+Left for back): no widget focused takes them (2026-12-03: trees, sliders and value
    /// fields took them, and the app never saw them). A multi-select list's Ctrl+arrows move its
    /// keyboard row, so only Alt is the app's there; this list isn't multi-select.
    #[test]
    fn navigation_keys_with_alt_ctrl_or_command_are_left_to_the_app() {
        use crate::input::{Key, Modifiers};
        use crate::widgets::{Column, ListOptions, Selection, SplitOptions, TabBarOptions, TableSort};
        #[derive(Default)]
        struct Nav {
            volume: f32,
            amount: f32,
            tab: usize,
            choice: usize,
            sel: Selection,
            sort: Option<TableSort>,
            table_sel: Selection,
            resized: bool,
            got: Vec<(Modifiers, Key)>,
        }
        const KEYS: [Key; 8] = [Key::Left, Key::Right, Key::Up, Key::Down, Key::Home, Key::End, Key::PageUp, Key::PageDown];
        let mods = [Modifiers::ALT, Modifiers::COMMAND, Modifiers { ctrl: true, ..Modifiers::NONE }];
        let mut h = crate::Harness::new_state(
            move |ui, s: &mut Nav| {
                ui.slider(&mut s.volume, 0.0..=100.0, "Volume");
                ui.drag_value(&mut s.amount, 1.0, Some(0.0..=100.0), "Amount");
                ui.tab_bar("tabs", &mut s.tab, &["One", "Two", "Three"], TabBarOptions::default());
                ui.combo("Kind", &mut s.choice, &["a", "b", "c"]);
                ui.virtual_list("files", ListOptions::new("Files", 5).height(60.0), &mut s.sel, |ui, row| {
                    ui.label(&format!("Row {}", row.index));
                });
                ui.tree("tree", "Tree", |ui| {
                    ui.tree_node("dir", "dir", false, true, false, |ui| {
                        ui.tree_node("inner", "inner", false, false, false, |_| {});
                    });
                    ui.tree_node("next", "next", false, false, false, |_| {});
                });
                ui.tree_node("alone", "alone", false, true, false, |ui| {
                    ui.label("Alone body");
                });
                let cols = [Column::new("name", "Name", 200.0)];
                s.resized |= ui.table("table", ListOptions::new("Table", 2).height(60.0), &cols, &mut s.sort, &mut s.table_sel, |ui, _| {
                    ui.label("cell");
                }).resized;
                ui.split("split", SplitOptions::horizontal("Panes", 200.0), |ui| ui.label("left"), |ui| ui.label("right"));
                for m in mods {
                    for k in KEYS {
                        if ui.shortcut(m, k) {
                            s.got.push((m, k));
                        }
                    }
                }
            },
            Nav { volume: 50.0, amount: 50.0, tab: 1, choice: 1, ..Default::default() },
        );
        h.set_size(vec2(800.0, 1200.0));
        h.step();
        let panes = h.get(Role::Splitter, "Panes").numeric.unwrap().value;
        let targets = [(Role::Slider, "Volume"), (Role::SpinButton, "Amount"), (Role::Tab, "Two"), (Role::ComboBox, "Kind"), (Role::ListBox, "Files"), (Role::TreeItem, "dir"), (Role::TreeItem, "alone"), (Role::Splitter, "Resize Name"), (Role::Splitter, "Panes")];
        for (role, label) in targets {
            h.focus(role, label);
            h.state_mut().got.clear();
            for m in mods {
                for k in KEYS {
                    h.shortcut(m, k);
                }
            }
            let got = h.state().got.len();
            assert_eq!(got, mods.len() * KEYS.len(), "{label}: every key reached the app");
            assert!(h.focused().is_some_and(|f| f.label == label), "{label}: focus stays");
        }
        let s = h.state();
        assert_eq!((s.volume, s.amount, s.tab, s.choice), (50.0, 50.0, 1, 1));
        assert!(s.sel.cursor().is_none() && !s.resized);
        assert!(h.query(Role::TreeItem, "inner").is_none() && h.query(Role::Label, "Alone body").is_none(), "nothing opened");
        assert_eq!(h.get(Role::Splitter, "Panes").numeric.unwrap().value, panes);
    }

    #[test]
    fn the_converted_widgets_take_nothing_behind_a_modal_dialog_or_disabled() {
        // Open and enabled, each of them acts
        let mut h = crate::Harness::new_state(converted_app, converted(false, false));
        h.set_size(vec2(800.0, 1200.0));
        try_converted(&mut h);
        let s = h.state();
        assert_eq!(s.name, "z");
        assert!(s.volume > 50.0);
        assert_eq!(s.tab, 1);
        assert_eq!(s.sel.selected().collect::<Vec<_>>(), vec![2]);
        assert!(s.resized);
        assert!(s.term_input > 0 && s.term_scrolled != 0);
        assert_ne!(s.code.text(), "fn main() {}");
        assert!(h.query(Role::TreeItem, "inner").is_some());
        assert!(h.query(Role::Label, "Hidden body").is_some());
        // Behind a modal dialog or disabled, none of them do
        for (dialog, disabled) in [(true, false), (false, true)] {
            let mut h = crate::Harness::new_state(converted_app, converted(dialog, disabled));
            h.set_size(vec2(800.0, 1200.0));
            try_converted(&mut h);
            let s = h.state();
            let what = format!("dialog {dialog}, disabled {disabled}");
            assert_eq!(s.name, "", "{what}");
            assert_eq!(s.volume, 50.0, "{what}");
            assert_eq!(s.tab, 0, "{what}");
            assert!(s.sel.is_empty(), "{what}");
            assert!(!s.resized, "{what}");
            assert_eq!((s.term_input, s.term_scrolled), (0, 0), "{what}");
            assert_eq!(s.code.text(), "fn main() {}", "{what}");
            assert!(h.query(Role::TreeItem, "inner").is_none(), "{what}");
            assert!(h.query(Role::Label, "Hidden body").is_none(), "{what}");
        }
    }

    #[test]
    fn the_wheel_scrolls_a_disabled_area_but_nothing_behind_a_modal_dialog() {
        let at_top = |dialog: bool, disabled: bool| {
            let mut h = crate::Harness::new_state(converted_app, converted(dialog, disabled));
            h.set_size(vec2(800.0, 1200.0));
            h.step();
            let view = h.get(Role::ScrollView, "").rect;
            h.scroll_at(view.center(), vec2(0.0, -200.0));
            !h.get(Role::Label, "Line 0").offscreen
        };
        assert!(!at_top(false, false), "open, it scrolls");
        assert!(!at_top(false, true), "disabled, it still scrolls to be read");
        assert!(at_top(true, false), "behind a modal dialog it doesn't");
    }

    #[test]
    fn a_screen_reader_cannot_scroll_what_is_behind_a_modal_dialog() {
        let mut h = crate::Harness::new_state(converted_app, converted(true, false));
        h.set_size(vec2(800.0, 1200.0));
        h.step();
        assert!(h.get(Role::Label, "Line 10").offscreen);
        assert!(!h.get(Role::Label, "Line 10").scrolls_into_view);
        h.request(Role::Label, "Line 10", AccessAction::ScrollIntoView);
        h.steps(3);
        assert!(h.get(Role::Label, "Line 10").offscreen);
    }

    #[test]
    fn the_terminal_and_the_code_editor_say_they_scroll_into_view() {
        let h = crate::Harness::new_state(converted_app, converted(false, false));
        assert!(h.get(Role::Terminal, "Terminal").scrolls_into_view);
        assert!(h.get(Role::Code, "Code").scrolls_into_view);
    }

    /// Every widget takes keys, typing, a screen reader's requests and the wheel through the
    /// input gate (`Ui::consume_key`, `Ui::take_wheel_y` and the rest), never from `Context` or
    /// the frame's input directly. Every file under `src/widgets` is read, so a new one is too.
    #[test]
    fn widgets_take_input_only_through_the_gate() {
        const BANNED: [&str; 12] = ["ctx.consume_key(", "ctx.consume_plain_key(", "ctx.consume_shortcut(", "ctx.take_access_request(", "ctx.input.events.remove(", "ctx.input.events.retain(", "ctx.input.events.drain(", "ctx.input.events = ", "ctx.input.events.iter(", "ctx.input.events.contains(", "mem::take(&mut self.ctx.input.events)", "ctx.input.wheel"];
        fn rust_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    rust_files(&path, out);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    out.push(path);
                }
            }
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        rust_files(&root.join("widgets"), &mut files);
        assert!(files.len() > 20, "the widgets were found: {files:?}");
        /// The lines of `source` outside items gated to tests (tests drive the context
        /// directly): after `#[cfg(test)]`, the item it gates, one line or to where its braces
        /// close. (Everything after the first `#[cfg(test)]` was passed over, so a test counter
        /// near a file's top hid the rest of it, 2026-12-03.)
        fn outside_tests(source: &str) -> Vec<(usize, &str)> {
            let mut out = Vec::new();
            let mut lines = source.lines().enumerate();
            while let Some((i, line)) = lines.next() {
                if line.trim() != "#[cfg(test)]" {
                    out.push((i, line));
                    continue;
                }
                let mut depth = 0i64;
                for (_, l) in lines.by_ref() {
                    depth += l.matches('{').count() as i64 - l.matches('}').count() as i64;
                    if depth <= 0 && (l.contains('}') || l.trim_end().ends_with([';', ','])) {
                        break;
                    }
                }
            }
            out
        }
        let mut found = Vec::new();
        let mut scanned = std::collections::HashMap::new();
        for path in files {
            let name = path.strip_prefix(&root).unwrap().display().to_string();
            let source = std::fs::read_to_string(&path).unwrap();
            let code = outside_tests(&source);
            found.extend(code.iter().filter(|(_, l)| !l.contains("input gate: exempt") && BANNED.iter().any(|b| l.contains(b))).map(|(i, l)| format!("{name}:{}: {}", i + 1, l.trim())));
            scanned.insert(name, code.iter().map(|(_, l)| *l).collect::<Vec<_>>().join("\n"));
        }
        // Each file is read to its end past its test counters and helpers: the last function
        // before its tests, in files that gate something to tests before it
        let late = [
            ("widgets/basic.rs", "fn paint_checker("),
            ("widgets/code_editor/mod.rs", "pub fn changed(&self)"),
            ("widgets/list.rs", "fn choose(selection"),
            ("widgets/icon.rs", "pub fn icon_button("),
            ("widgets/code_editor/view.rs", "pub fn code_editor_at("),
            ("widgets/rich_text.rs", "pub fn selectable_label("),
            ("widgets/terminal.rs", "fn word_cells("),
            ("widgets/code_editor/text.rs", "pub fn find_all("),
            ("widgets/code_editor/history.rs", "pub fn can_redo("),
        ];
        for (file, line) in late {
            assert!(scanned.get(file).is_some_and(|code| code.contains(line)), "{file} was read as far as {line}");
        }
        assert!(scanned.values().all(|code| !code.contains("mod tests {")), "test modules are passed over");
        assert!(found.is_empty(), "input taken round the gate:\n{}", found.join("\n"));
    }

    #[test]
    fn a_screen_reader_asking_to_see_a_widget_scrolls_it_into_view() {
        let mut h = crate::Harness::new(|ui| {
            ui.scroll_area("list", 100.0, |ui| {
                for i in 0..40 {
                    ui.label(&format!("Row {i}"));
                }
            });
        });
        assert!(h.get(Role::Label, "Row 30").offscreen);
        assert!(h.get(Role::Label, "Row 30").scrolls_into_view);
        h.request(Role::Label, "Row 30", AccessAction::ScrollIntoView);
        h.wait_for(|t| t.find(Role::Label, "Row 30").is_some_and(|n| !n.offscreen)).unwrap();
        assert!(h.get(Role::Label, "Row 0").offscreen, "scrolled down to it");
    }

    #[test]
    fn a_drag_ends_when_a_modal_dialog_opens_over_it() {
        let mut h = crate::Harness::new_state(
            |ui, s: &mut (f32, bool)| {
                ui.slider(&mut s.0, 0.0..=1.0, "");
                ui.dialog(&mut s.1, "Saved", |ui| ui.label("Done"));
            },
            (0.0, false),
        );
        let r = h.get(Role::Slider, "").rect;
        h.drag_hold(vec2(r.min.x + 2.0, r.center().y), vec2(r.center().x, r.center().y));
        let held = h.state().0;
        assert!(held > 0.2, "dragged: {held}");
        // (The app opens a dialog while the slider is held)
        h.state_mut().1 = true;
        h.steps(2);
        let at = h.state().0;
        h.release_at(vec2(r.max.x - 2.0, r.center().y));
        assert_eq!(h.state().0, at, "moving over the dialog doesn't change what's behind it");
    }

    #[test]
    fn automatic_ids_never_match_a_numbered_push_id() {
        let names = ["One", "Two", "Three"];
        let mut h = crate::Harness::new(move |ui| {
            ui.horizontal(|ui| {
                ui.button("A");
            });
            for (i, n) in names.iter().enumerate() {
                ui.push_id(i, |ui| {
                    ui.button(n);
                });
            }
            ui.button("Last");
        });
        h.step();
        let ids: std::collections::HashSet<Id> = h.all(Role::Button).iter().map(|n| n.id).collect();
        assert_eq!(ids.len(), 5, "every button its own id");
        assert_eq!(h.get(Role::Button, "A").label, "A");
        let mut seen = Vec::new();
        for _ in 0..5 {
            h.press(Key::Tab);
            seen.push(h.focused().map(|n| n.label).unwrap_or_default());
        }
        assert_eq!(seen, ["A", "One", "Two", "Three", "Last"]);
        // (Nor `make_id` of a number: a widget's own id from a list's index)
        let mut ctx = Context::new();
        ctx.begin_frame(crate::input::UiInput::default());
        let mut ui = ctx.ui(Rect::from_min_size(Vec2::ZERO, vec2(100.0, 100.0)), "t");
        let made = ui.make_id(1usize);
        assert_ne!(ui.next_id(), made);
    }

    #[test]
    fn layout_sizes_that_are_not_numbers_place_nothing_and_panic_nowhere() {
        let mut h = crate::Harness::new_state(
            |ui, v: &mut f32| {
                ui.horizontal(|ui| {
                    ui.add_space(f32::INFINITY);
                    ui.slider(v, 0.0..=1.0, "Level");
                });
                ui.add_space(f32::NAN);
                ui.allocate(vec2(f32::NAN, f32::NEG_INFINITY));
                ui.vertical_sized(f32::NAN, |ui| ui.slider(v, 0.0..=1.0, "Narrow"));
                let mut child = ui.child_ui(Rect::from_min_max(vec2(f32::NAN, 0.0), vec2(f32::INFINITY, f32::NAN)), Direction::Vertical);
                child.slider(v, 0.0..=1.0, "Child");
                ui.scroll_area("s", f32::NAN, |ui| ui.button("Scrolled"));
                ui.button("After");
            },
            0.5,
        );
        h.step();
        for (role, label) in [(Role::Slider, "Level"), (Role::Slider, "Narrow"), (Role::Slider, "Child"), (Role::ScrollView, ""), (Role::Button, "Scrolled"), (Role::Button, "After")] {
            let r = h.get(role, label).rect;
            assert!(r.min.x.is_finite() && r.min.y.is_finite() && r.max.x.is_finite() && r.max.y.is_finite(), "{label}: {r:?}");
        }
        // A root UI given a rect that isn't one
        let mut ctx = Context::new();
        let out = ctx.run(crate::input::UiInput::default(), Rect::from_min_max(vec2(f32::NAN, f32::NAN), vec2(f32::NAN, f32::INFINITY)), |ui| {
            let mut v = 0.5;
            ui.slider(&mut v, 0.0..=1.0, "Root");
        });
        let r = out.access.find(Role::Slider, "Root").unwrap().rect;
        assert!(r.min.x.is_finite() && r.max.y.is_finite(), "{r:?}");
        ctx.set_pixels_per_point(f32::INFINITY);
        ctx.set_pixels_per_point(f32::NAN);
        assert_eq!(ctx.pixels_per_point(), 1.0);
    }

    /// Two root UIs: "main" with a modal dialog in it, and "side", begun after it, with a
    /// slider and a button with a context menu.
    struct Roots {
        open: bool,
        v: f32,
        menu: bool,
        clicked: u32,
        /// The context menu's item chosen, and the pointer over it (`pointer_over`).
        deleted: bool,
        over_item: bool,
    }

    fn roots(ctx: &mut Context, input: crate::input::UiInput, s: &mut Roots) -> crate::context::FrameOutput {
        ctx.begin_frame(input);
        {
            let mut ui = ctx.ui(Rect::from_min_size(vec2(0.0, 0.0), vec2(400.0, 400.0)), "main");
            ui.label("Main");
            ui.dialog(&mut s.open, "Modal", |ui| ui.button("OK"));
        }
        {
            let mut ui = ctx.ui(Rect::from_min_size(vec2(400.0, 0.0), vec2(300.0, 400.0)), "side");
            ui.slider(&mut s.v, 0.0..=1.0, "");
            let r = ui.button("Side");
            s.clicked += r.clicked as u32;
            let mut chosen = false;
            let mut over = false;
            s.menu |= ui
                .context_menu(&r, |ui| {
                    let d = ui.menu_item("Delete");
                    chosen = d.clicked();
                    over = ui.pointer_over(d.rect);
                })
                .is_some();
            s.deleted |= chosen;
            s.over_item = over;
        }
        ctx.end_frame()
    }

    #[test]
    fn a_modal_dialog_keeps_the_pointer_from_every_root_ui_behind_it() {
        use crate::input::{ButtonState, UiInput};
        let mut ctx = Context::new();
        let mut s = Roots { open: true, v: 0.0, menu: false, clicked: 0, deleted: false, over_item: false };
        let mut out = crate::context::FrameOutput::default();
        for _ in 0..3 {
            out = roots(&mut ctx, UiInput::default(), &mut s);
        }
        let ok = out.access.find(Role::Button, "OK").unwrap().id;
        assert_eq!(ctx.focused(), Some(ok));
        // (What it covers, for a host showing it in a surface of its own: the whole window)
        let dialog = out.access.find(Role::Dialog, "Modal").unwrap().id;
        let covers = ctx.popup_rects().iter().find(|(id, _)| *id == dialog).unwrap().1;
        assert!(covers.contains(vec2(650.0, 300.0)), "{covers:?}");
        let (slider, side) = (out.access.find(Role::Slider, "").unwrap().rect, out.access.find(Role::Button, "Side").unwrap().rect);
        let down = ButtonState { down: true, pressed: true, released: false };
        let up = ButtonState { down: false, pressed: false, released: true };
        let at = |p: Vec2, primary, secondary| UiInput { pointer: Some(p), primary, secondary, ..Default::default() };
        let p = side.center();
        let hovered = roots(&mut ctx, at(p, ButtonState::default(), ButtonState::default()), &mut s);
        assert_eq!(hovered.cursor, crate::context::CursorIcon::Default, "the button behind it isn't hovered");
        assert!(!hovered.wants_pointer);
        roots(&mut ctx, at(p, ButtonState::default(), down), &mut s);
        roots(&mut ctx, at(p, ButtonState::default(), up), &mut s);
        roots(&mut ctx, UiInput::default(), &mut s);
        assert!(!s.menu, "nor its context menu opened");
        assert_eq!(ctx.focused(), Some(ok), "focus stays in the dialog");
        roots(&mut ctx, at(p, down, ButtonState::default()), &mut s);
        roots(&mut ctx, at(p, up, ButtonState::default()), &mut s);
        assert_eq!(s.clicked, 0, "nor clicked");
        let p = vec2(slider.max.x - 4.0, slider.center().y);
        roots(&mut ctx, at(p, down, ButtonState::default()), &mut s);
        roots(&mut ctx, at(p, up, ButtonState::default()), &mut s);
        assert_eq!(s.v, 0.0, "the slider behind it isn't pressed");
        // Closed, the side takes the pointer again
        s.open = false;
        roots(&mut ctx, UiInput::default(), &mut s);
        roots(&mut ctx, UiInput::default(), &mut s);
        let p = side.center();
        roots(&mut ctx, at(p, down, ButtonState::default()), &mut s);
        roots(&mut ctx, at(p, up, ButtonState::default()), &mut s);
        assert_eq!(s.clicked, 1);
    }

    #[test]
    fn a_menu_open_behind_a_modal_dialog_takes_no_pointer() {
        use crate::input::{ButtonState, UiInput};
        let mut ctx = Context::new();
        let mut s = Roots { open: false, v: 0.0, menu: false, clicked: 0, deleted: false, over_item: false };
        let mut out = crate::context::FrameOutput::default();
        for _ in 0..2 {
            out = roots(&mut ctx, UiInput::default(), &mut s);
        }
        let side = out.access.find(Role::Button, "Side").unwrap().rect.center();
        let down = ButtonState { down: true, pressed: true, released: false };
        let up = ButtonState { down: false, pressed: false, released: true };
        let at = |p: Vec2, primary, secondary| UiInput { pointer: Some(p), primary, secondary, ..Default::default() };
        roots(&mut ctx, at(side, ButtonState::default(), down), &mut s);
        roots(&mut ctx, at(side, ButtonState::default(), up), &mut s);
        let out = roots(&mut ctx, UiInput::default(), &mut s);
        let item = out.access.find(Role::MenuItem, "Delete").expect("its menu open").rect.center();
        // The app opens a dialog with the menu open: focus goes to the dialog, so the menu,
        // which closes when it loses focus, closes; the dialog is drawn and hit on top
        s.open = true;
        ctx.set_separate_popups(true);
        roots(&mut ctx, UiInput::default(), &mut s);
        let out = roots(&mut ctx, UiInput::default(), &mut s);
        let dialog = out.access.find(Role::Dialog, "Modal").unwrap().id;
        assert!(out.access.find(Role::MenuItem, "Delete").is_none(), "the menu behind closed");
        assert_eq!(out.popups.last().unwrap().id, dialog, "the dialog is drawn on top");
        assert_eq!(ctx.popup_rects().last().unwrap().0, dialog, "and hit on top");
        roots(&mut ctx, at(item, ButtonState::default(), ButtonState::default()), &mut s);
        assert!(!s.over_item, "the pointer doesn't reach the menu behind the dialog");
        roots(&mut ctx, at(item, down, ButtonState::default()), &mut s);
        roots(&mut ctx, at(item, up, ButtonState::default()), &mut s);
        assert!(!s.deleted, "nor is its item chosen");
    }

    #[test]
    fn a_picker_open_behind_a_modal_dialog_is_not_pressed() {
        use crate::input::{ButtonState, UiInput};
        let frame = |ctx: &mut Context, input: UiInput, open: &mut bool, rgba: &mut [f32; 4]| {
            ctx.begin_frame(input);
            {
                let mut ui = ctx.ui(Rect::from_min_size(vec2(0.0, 0.0), vec2(400.0, 400.0)), "main");
                ui.dialog(open, "Modal", |ui| ui.button("OK"));
            }
            {
                let mut ui = ctx.ui(Rect::from_min_size(vec2(400.0, 0.0), vec2(300.0, 400.0)), "side");
                ui.color_edit(rgba, "Colour");
            }
            ctx.end_frame()
        };
        let mut ctx = Context::new();
        let (mut open, mut rgba) = (false, [1.0, 0.0, 0.0, 1.0]);
        let out = frame(&mut ctx, UiInput::default(), &mut open, &mut rgba);
        let swatch = out.access.find(Role::ColorWell, "Colour").unwrap().rect.center();
        let down = ButtonState { down: true, pressed: true, released: false };
        let up = ButtonState { down: false, pressed: false, released: true };
        frame(&mut ctx, UiInput { pointer: Some(swatch), primary: down, ..Default::default() }, &mut open, &mut rgba);
        frame(&mut ctx, UiInput { pointer: Some(swatch), primary: up, ..Default::default() }, &mut open, &mut rgba);
        let picker = ctx.popup_rects().last().copied().unwrap().1;
        // The app opens a dialog with the picker open: a modal dialog closes it (as it does a
        // menu or a dropdown), so it isn't left drawn under the dialog, out of reach (it was
        // until 2026-12-03, drawn after the dialog and hit under it)
        open = true;
        ctx.set_separate_popups(true);
        frame(&mut ctx, UiInput::default(), &mut open, &mut rgba);
        let out = frame(&mut ctx, UiInput::default(), &mut open, &mut rgba);
        let dialog = out.access.find(Role::Dialog, "Modal").unwrap().id;
        // (The picker drawn going, under the dialog, taking nothing)
        assert_eq!(ctx.popup_rects().len(), 1, "the dialog only");
        assert_eq!(out.popups.last().unwrap().id, dialog);
        assert_eq!(out.access.find(Role::ColorWell, "Colour").unwrap().expanded, Some(false), "the picker closed");
        assert_eq!(ctx.popup_rects().last().unwrap().0, dialog, "and the dialog is hit");
        let p = vec2(picker.min.x + 20.0, picker.min.y + 100.0);
        frame(&mut ctx, UiInput { pointer: Some(p), primary: down, ..Default::default() }, &mut open, &mut rgba);
        frame(&mut ctx, UiInput { pointer: Some(p), primary: up, ..Default::default() }, &mut open, &mut rgba);
        assert_eq!(rgba, [1.0, 0.0, 0.0, 1.0], "where its square was isn't pressed");
    }

    #[test]
    fn a_double_click_needs_the_second_press_near_the_first() {
        let mut ctx = Context::new();
        let r = Rect::from_min_size(vec2(10.0, 10.0), vec2(200.0, 20.0));
        let click = |ctx: &mut Context, p: Vec2| {
            let mut double = false;
            for (pressed, released) in [(true, false), (false, true)] {
                frame(ctx, p, pressed, released, |ui| {
                    let id = ui.next_id();
                    double |= ui.interact(r, id, Sense::CLICK).double_clicked;
                });
            }
            double
        };
        assert!(!click(&mut ctx, vec2(20.0, 15.0)));
        // Soon after, but far along the widget: a click of its own
        assert!(!click(&mut ctx, vec2(150.0, 15.0)), "far from the first press");
        // Again at about the same place: a double click
        assert!(click(&mut ctx, vec2(151.0, 16.0)), "near the first press");
    }

    /// In a scroll area, a measured table narrower than the area lays out the cells of columns
    /// out of its sight, clipped to nothing: their buttons are passed over by Tab though they
    /// sit across from the area's view. (Only being beside the area's view counted, so Tab
    /// reached buttons no one could see.)
    #[test]
    fn tab_passes_over_widgets_clipped_to_nothing_in_a_scroll_area() {
        use crate::access::Role;
        use crate::input::Key;
        use crate::widgets::{Column, ListOptions, Selection};
        let mut h = crate::harness::Harness::new_state(
            |ui, s: &mut (Option<crate::widgets::TableSort>, Selection)| {
                ui.button("Before");
                ui.scroll_area("sa", 300.0, |ui| {
                    let at = ui.cursor();
                    let mut narrow = ui.child_ui(Rect::from_min_size(at, vec2(250.0, 200.0)), Direction::Vertical);
                    let cols = [Column::new("a", "A", 300.0), Column::new("b", "B", 200.0)];
                    narrow.table("t", ListOptions::new("Table", 2).height(150.0).measured(), &cols, &mut s.0, &mut s.1, |ui, c| {
                        ui.button(&format!("r{}c{}", c.row, c.column));
                    });
                    let used = narrow.used_rect();
                    ui.allocate(used.size());
                });
                ui.button("After");
            },
            (None, Selection::new()),
        );
        h.set_size(vec2(800.0, 600.0));
        h.steps(2);
        h.focus(Role::Button, "Before");
        // (Column B's buttons, out of sight, aren't given to a screen reader: focus on one is on
        // nothing it knows of)
        let mut seen = Vec::new();
        for _ in 0..8 {
            h.press(Key::Tab);
            let f = h.focused().map(|n| (n.role, n.label));
            if f == Some((Role::Button, "After".to_string())) {
                break;
            }
            seen.push(f);
        }
        // (Tab goes on through the columns' headers and edges past the table's view, each
        // scrolled to: once column B is, column A's buttons are the ones out of its sight)
        let stop = |role: Role, label: &str| Some((role, label.to_string()));
        assert_eq!(
            seen,
            [stop(Role::ColumnHeader, "A"), stop(Role::Splitter, "Resize A"), stop(Role::ColumnHeader, "B"), stop(Role::Splitter, "Resize B"), stop(Role::Button, "r0c1"), stop(Role::Button, "r1c1"), stop(Role::Group, "")],
            "column A is out of the table's sight"
        );
    }

    /// A right click is one on a widget that's dragged too (a field, a slider) as on a button,
    /// unless it was dragged: a slider's fine adjustment with the secondary button isn't one.
    #[test]
    fn a_right_click_is_a_secondary_click_on_widgets_that_are_dragged_too() {
        let mut h = crate::harness::Harness::new_state(
            |ui, s: &mut (String, f32, [bool; 3], [Rect; 3])| {
                let responses = [ui.text_edit(&mut s.0, "Name"), ui.slider(&mut s.1, 0.0..=10.0, "Size"), ui.button("Go")];
                for (k, r) in responses.iter().enumerate() {
                    s.2[k] |= r.secondary_clicked;
                    s.3[k] = r.rect;
                }
            },
            (String::from("hello"), 5.0, [false; 3], [Rect::NOTHING; 3]),
        );
        h.step();
        let (sec, press, held, up) = (
            |b: ButtonState| UiInput { secondary: b, ..Default::default() },
            ButtonState { down: true, pressed: true, released: false },
            ButtonState { down: true, pressed: false, released: false },
            ButtonState { down: false, pressed: false, released: true },
        );
        for k in 0..3 {
            let at = h.state().3[k].center();
            h.hover_at(at);
            h.run(sec(press));
            h.run(sec(up));
            h.step();
        }
        assert_eq!(h.state().2, [true; 3], "the field, the slider and the button");
        // Dragged with it (the slider's fine adjustment), and let go over it: no click
        h.state_mut().2 = [false; 3];
        let at = h.state().3[1].center();
        h.hover_at(at);
        h.run(sec(press));
        h.run(UiInput { pointer: Some(at + vec2(30.0, 0.0)), ..sec(held) });
        h.run(UiInput { pointer: Some(at + vec2(30.0, 0.0)), ..sec(up) });
        h.step();
        assert!(!h.state().2[1], "a drag isn't a click");
        // A tremor under the threshold is still a click
        let at = h.state().3[1].center();
        h.hover_at(at);
        h.run(sec(press));
        h.run(UiInput { pointer: Some(at + vec2(2.0, 0.0)), ..sec(held) });
        h.run(UiInput { pointer: Some(at + vec2(2.0, 0.0)), ..sec(up) });
        h.step();
        assert!(h.state().2[1], "a click");
    }
}
