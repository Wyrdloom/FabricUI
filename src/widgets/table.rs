//! Tables: a virtual list of rows under a header of columns that sort and resize.

use super::list::{ListOptions, ListResponse, ListRoles, Selection, clamp_offset, leaf_text};
use super::split::{SizeState, finite};
use crate::access::{AccessAction, Numeric, Role, SortDirection};
use crate::context::CursorIcon;
use crate::geom::{Rect, vec2};
use crate::input::Key;
use crate::Id;
use crate::ui::{Direction, Sense, Ui};
use std::hash::Hash;

/// One column of a table.
#[derive(Copy, Clone, Debug)]
pub struct Column<'a> {
    /// Names the column to the app (in `TableSort`) and keeps its width from run to run.
    pub id: &'a str,
    /// Its header's text.
    pub title: &'a str,
    /// Its width until the user drags it.
    pub width: f32,
    /// The least it can be dragged to.
    pub min_width: f32,
    /// Clicking its header sorts by it.
    pub sortable: bool,
    /// Its header is dragged (or moved with Ctrl+Shift+Left and Right) to put it in another
    /// place. A column that isn't stays where it is: others moving can't shift it.
    pub movable: bool,
}

impl<'a> Column<'a> {
    /// A sortable column `width` points wide, no narrower than 30.
    pub fn new(id: &'a str, title: &'a str, width: f32) -> Column<'a> {
        Column { id, title, width, min_width: 30.0, sortable: true, movable: true }
    }

    /// The least it can be dragged to.
    pub fn min_width(mut self, w: f32) -> Self {
        self.min_width = w;
        self
    }

    /// Clicking its header doesn't sort.
    pub fn unsortable(mut self) -> Self {
        self.sortable = false;
        self
    }

    /// It stays in its place: its header isn't dragged, and others moving can't shift it.
    pub fn fixed(mut self) -> Self {
        self.movable = false;
        self
    }
}

/// The order the user put a table's columns in, by their ids, kept by the table (see
/// `Context::saved_column_orders`). Empty: the app's order.
#[derive(Default, Clone, Debug, PartialEq)]
pub(crate) struct ColumnOrder {
    pub ids: Vec<String>,
}

impl ColumnOrder {
    /// In the app's order, as it starts.
    pub(crate) fn at_rest(&self) -> bool {
        self.ids.is_empty()
    }
}

impl crate::context::Context {
    /// Every table's column order as the user left it (by the table's id, the columns' ids in
    /// order), for an app to keep between runs (see `restore_column_orders`), as `saved_sizes`
    /// keeps their widths.
    pub fn saved_column_orders(&self) -> Vec<(u64, Vec<String>)> {
        let mut out: Vec<(u64, Vec<String>)> = self.memory.data.iter().filter_map(|(id, d)| d.downcast_ref::<ColumnOrder>().filter(|o| !o.at_rest()).map(|o| (id.0, o.ids.clone()))).collect();
        out.sort_unstable_by_key(|o| o.0);
        out
    }

    /// Puts tables' columns in the orders `saved_column_orders` gave (ids are the same from run
    /// to run: made from the tables' id sources). Columns named that a table no longer has are
    /// passed over, and those it has that aren't named come after the rest.
    pub fn restore_column_orders(&mut self, orders: &[(u64, Vec<String>)]) {
        for (id, ids) in orders {
            self.state::<ColumnOrder>(Id(*id)).ids = ids.clone();
        }
    }
}

/// The columns' places as shown, as indexes into `columns`: in the order `order` names them,
/// those it doesn't name after, in theirs. A column that isn't movable keeps its own place.
fn shown_order(columns: &[Column], order: &[String]) -> Vec<usize> {
    if order.is_empty() {
        return (0..columns.len()).collect();
    }
    let at: std::collections::HashMap<&str, usize> = order.iter().enumerate().map(|(i, id)| (id.as_str(), i)).collect();
    let mut movable: Vec<usize> = (0..columns.len()).filter(|&k| columns[k].movable).collect();
    // (Named first in the order named, the rest after them in theirs: a stable sort)
    movable.sort_by_key(|&k| at.get(columns[k].id).copied().unwrap_or(usize::MAX));
    let mut rest = movable.into_iter();
    (0..columns.len()).map(|k| if columns[k].movable { rest.next().unwrap_or(k) } else { k }).collect()
}

/// `shown` (places as indexes into the columns) with the column at place `from` put before
/// the one at place `to` (`to` past the last: at the end), or None when nothing moves or a
/// column that isn't movable would.
fn moved_order(columns: &[Column], shown: &[usize], from: usize, to: usize) -> Option<Vec<usize>> {
    let mut out = shown.to_vec();
    let k = out.remove(from);
    let to = if to > from { to - 1 } else { to };
    out.insert(to.min(out.len()), k);
    let fixed_moved = out.iter().zip(shown).any(|(a, b)| a != b && (!columns[*a].movable || !columns[*b].movable));
    (out != shown && columns[k].movable && !fixed_moved).then_some(out)
}

/// The column a table is sorted by, and which way. The app keeps it and sorts its rows by it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableSort {
    /// The column's `id`.
    pub column: String,
    pub direction: SortDirection,
}

/// The cell being drawn, as the cell closure gets it.
/// What `Ui::table_with_detail` draws under one row: the row, and what draws there.
pub type RowDetail<'d> = (usize, &'d mut dyn FnMut(&mut Ui));

#[derive(Copy, Clone, Debug)]
pub struct TableCell {
    pub row: usize,
    /// Its column's index in the columns given to the table, wherever the user moved it.
    pub column: usize,
    /// Its row is chosen.
    pub selected: bool,
    /// Where it is.
    pub rect: Rect,
}

/// What happened to a table this frame.
#[derive(Clone, Debug, Default)]
pub struct TableResponse {
    /// Its rows, as a list (selection, activation, context menu, the rows in view).
    pub list: ListResponse,
    /// A header was clicked: `sort` says how to sort the rows now.
    pub sort_changed: bool,
    /// A column was resized.
    pub resized: bool,
    /// The columns were put in another order (see `Context::saved_column_orders`).
    pub reordered: bool,
}

/// How wide the handle at a header's right edge is.
const EDGE: f32 = 6.0;

/// The widest a column can be.
const MAX_COLUMN_WIDTH: f32 = 1e6;

/// The least width of column `c`: its own, when that's a width.
fn least_width(c: &Column) -> f32 {
    if c.min_width.is_finite() { c.min_width.clamp(0.0, MAX_COLUMN_WIDTH) } else { 0.0 }
}

/// A width for a column (kept, dragged, or set by a screen reader) made sane: no narrower than
/// `least`, no wider than `MAX_COLUMN_WIDTH`, and `least` when it isn't a width at all.
fn column_width(w: f32, least: f32) -> f32 {
    if w.is_finite() { w.max(least).min(MAX_COLUMN_WIDTH) } else { least }
}

/// How far a table wider than its view is scrolled sideways, kept between frames.
#[derive(Default, Clone, Copy)]
pub(crate) struct SideScroll {
    offset: f32,
    drag_start: f32,
    /// The header or column edge focused last frame: one focused since is scrolled to.
    focused: Option<Id>,
}

/// The sideways offset that brings `left..right` (from the columns' start) into a view `view`
/// wide scrolled to `offset`, moving it as little as it can.
fn offset_showing(offset: f32, left: f32, right: f32, view: f32) -> f32 {
    if left < offset {
        left
    } else if right > offset + view {
        (right - view).min(left)
    } else {
        offset
    }
}

impl SideScroll {
    /// Scrolled to its left, as it starts.
    pub(crate) fn at_rest(&self) -> bool {
        self.offset == 0.0
    }
}

/// The most cells out of sight sideways a measured table lays out a frame, over all its rows.
const MEASURE_BUDGET: usize = 128;

/// The most rows a measured table keeps the out-of-sight heights of (past it, only the rows
/// drawn this frame are kept).
const MEASURE_ROWS_KEPT: usize = 1024;

/// How tall a measured row's cells out of sight sideways are, found a few at a time: they're
/// gone through from the first column to the last (a sweep), `MEASURE_BUDGET` a frame across
/// the rows in view, then again (but only once every row drawn has had its first sweep).
#[derive(Default, Clone, Copy)]
struct RowMeasure {
    /// The tallest cell of the last whole sweep (below the row's top). Once the rows change,
    /// it's what the row is taken to be until a sweep of what's in it now is done.
    tallest: f32,
    /// The tallest cell of the sweep going on, the cells in view included.
    sweep: f32,
    /// The next column the sweep lays out.
    next: usize,
    /// A whole sweep of what's in the row now is done: `tallest` holds.
    swept: bool,
    /// The frame the row was last drawn in.
    frame: u64,
    /// The columns in view when it was last drawn (first, past the last) and how tall their
    /// cells were: the same columns at another height means what's in the rows changed.
    seen: Option<(usize, usize, f32)>,
}

impl RowMeasure {
    /// How tall the row's cells are, as far as is known: never less than the last whole sweep
    /// found (it's shorter only once a whole sweep says so).
    fn height(&self) -> f32 {
        self.tallest.max(self.sweep)
    }
}

/// A measured table's out-of-sight row heights, while it's drawn. (Not kept state: it goes with
/// the rest once the table isn't drawn for a while, as the list's measured heights do.)
#[derive(Default)]
pub(crate) struct MeasuredCells {
    rows: std::collections::HashMap<usize, RowMeasure>,
    /// The columns' widths these heights were measured at (cells wrap by them).
    widths: u64,
    /// A row drawn the last frame hadn't been through all its columns once.
    unswept: bool,
    /// Sweeping again: the row (by its place among those drawn) the sweeps go on from this
    /// frame, where the budget ran out last frame. (From the first row each frame, a row with
    /// more columns out of sight than the budget took it all, and the rows below never swept.)
    turn: usize,
    /// How many rows there were, and `ListOptions::version`, the last frame.
    rows_total: usize,
    version: u64,
    /// The rows changed in a way found only as the last frame ended (sorted by the app after
    /// `table` returned, or seen to be other rows): they're measured again from this frame.
    stale_next: bool,
}

impl MeasuredCells {
    /// What's in the rows changed: each sweeps again from its first column, taken to be as tall
    /// as it was until that sweep is done.
    fn stale(&mut self) {
        for m in self.rows.values_mut() {
            (m.tallest, m.sweep, m.next, m.swept, m.seen) = (m.height(), 0.0, 0, false, None);
        }
    }
}

/// A key for `widths`, which changes when any of them does.
fn widths_key(widths: &[f32]) -> u64 {
    use std::hash::Hasher;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for w in widths {
        h.write_u32(w.to_bits());
    }
    h.write_usize(widths.len());
    h.finish()
}

/// The left and right of `clip`, or an empty span when it's empty (nothing of it can be seen).
fn seen_span(clip: Rect) -> (f32, f32) {
    if clip.max.x > clip.min.x && clip.max.y > clip.min.y { (clip.min.x, clip.max.x) } else { (f32::INFINITY, f32::NEG_INFINITY) }
}

impl Ui<'_> {
    /// A table: a header of `columns` above `options.rows` rows, drawing only the rows in view
    /// (`cell` runs once for each cell of each, in a UI of the cell's size), as fast for a
    /// hundred thousand rows as for ten. Clicking a sortable header sets `sort` to it
    /// (ascending, then descending): the app sorts its rows to match. A header's right edge is
    /// dragged to resize its column, or focused and moved with Left and Right (Shift for finer
    /// steps), and widths are kept by the columns' ids (see `Context::saved_sizes`). Rows are
    /// chosen as in `virtual_list`. Columns wider than the view scroll sideways, header and
    /// rows together: with a scrollbar under the rows, the wheel sideways, or Shift and the
    /// wheel. Tab goes through the sortable headers and the edges, past the view too, each
    /// scrolled into view as it's reached (or asked for by a screen reader).
    ///
    /// For a screen reader it's a table of rows of cells, under a row of column headers that
    /// say which is sorted and which way.
    ///
    /// A measured table (`ListOptions::measured`) keeps this: after any change (a scroll, a
    /// sort, rows filtered or replaced, what's in them changed, a column's width), within a
    /// bounded number of frames (about rows drawn × columns out of sight / 128) each row drawn
    /// is as tall as its tallest cell, columns out of sight sideways included; frames are asked
    /// for until it is, and none after. It finds the changes it can see: other columns' widths,
    /// a header clicked (the rows are measured again from the next frame, since the app sorts
    /// after this returns), another number of rows, a cell in view another height than it was,
    /// or a row measured again coming out another height. A change only to cells out of sight
    /// sideways can't be seen until then: an app that changes rows in place says so with
    /// `ListOptions::version`.
    pub fn table(&mut self, id_source: impl Hash, options: ListOptions, columns: &[Column], sort: &mut Option<TableSort>, selection: &mut Selection, cell: impl FnMut(&mut Ui, &TableCell)) -> TableResponse {
        self.table_with_detail(id_source, options, columns, sort, selection, cell, None)
    }

    /// `table`, with `detail` drawn across the rows' width under row `detail.0` (more about the
    /// row chosen, say), scrolled with the rows and as tall as what's drawn in it: the rows are
    /// measured (`ListOptions::measured`) while there's one.
    #[allow(clippy::too_many_arguments)]
    pub fn table_with_detail(&mut self, id_source: impl Hash, options: ListOptions, columns: &[Column], sort: &mut Option<TableSort>, selection: &mut Selection, mut cell: impl FnMut(&mut Ui, &TableCell), mut detail: Option<RowDetail<'_>>) -> TableResponse {
        let options = if detail.is_some() { ListOptions { measured: true, ..options } } else { options };
        let theme = self.theme().clone();
        let id = self.make_id(("table", id_source));
        let start = self.cursor();
        let w = self.available_width();
        let mut out = TableResponse::default();
        self.access_node(id, Rect::from_min_size(start, vec2(w, 0.0)), Role::Table, options.label);

        // The columns in the order the user put them in (`given[k]`: the app's index of the
        // column shown at place `k`, which its cells are drawn with)
        let order_id = id.with("order");
        let mut given = shown_order(columns, &self.ctx.state::<ColumnOrder>(order_id).ids);
        let mut shown: Vec<Column> = given.iter().map(|&k| columns[k]).collect();
        let self_columns = columns;
        let columns = &shown[..];

        // Column widths, kept by id
        // (Made sane as they come in: from the app, or kept from a run before)
        let mut widths: Vec<f32> = columns.iter().map(|c| {
            let cid = id.with(("column", c.id));
            let kept = self.kept_size(cid, c.width);
            let w = column_width(kept, least_width(c));
            // (A width the user set is kept as it's taken; the app's is made sane each frame)
            let st = self.ctx.state::<SizeState>(cid);
            if w != kept && st.user {
                st.size = w;
            }
            w
        }).collect();

        // Sideways: the columns past the view's width (beside the rows' scrollbar), scrolled
        // to by the wheel over the table. The header, the rows and how far they scroll all go
        // by that width, so columns that fit only under the scrollbar's place can still be
        // scrolled to.
        let bar_w = theme.scrollbar_width;
        let side_id = id.with("side");
        let mut side = *self.ctx.state::<SideScroll>(side_id);
        let columns_w = |widths: &[f32]| widths.iter().sum::<f32>();
        let view_w = (w - bar_w - 2.0).max(1.0);
        let max_side = |widths: &[f32]| (columns_w(widths) - view_w).max(0.0);
        let table_h = if options.height.is_finite() { options.height } else { self.fill_height() };
        let table_rect = Rect::from_min_size(start, vec2(w, table_h));
        let wheel = self.wheel_over(table_rect);
        if max_side(&widths) > 0.0 {
            if wheel.x != 0.0 {
                side.offset -= self.take_wheel_x(table_rect);
            } else if wheel.y != 0.0 && self.modifiers().shift {
                side.offset -= self.take_wheel_y(table_rect);
            }
        }
        side.offset = clamp_offset(side.offset as f64, max_side(&widths)) as f32;

        // From the keyboard and screen readers: the focused column's header or edge, and the
        // columns beside it, are drawn (and Tab stops) though out of view, so Tab and Shift+Tab
        // go on through the columns past the view; one focused since last frame, or that a
        // screen reader asks to see, is scrolled into view (2026-12-03: columns scrolled aside
        // couldn't be reached)
        let column_ids = |k: usize| {
            let cid = id.with(("column", columns[k].id));
            (cid, cid.with("edge"))
        };
        let focus = self.ctx.memory.focus;
        let focus_col = focus.and_then(|f| (0..columns.len()).find(|&k| {
            let (cid, eid) = column_ids(k);
            f == cid || f == eid
        }));
        let left_of = |widths: &[f32], k: usize| widths[..k].iter().sum::<f32>();
        let mut show: Option<(f32, f32)> = None;
        if let Some(k) = focus_col
            && side.focused != focus
        {
            let (cid, _) = column_ids(k);
            let left = left_of(&widths, k);
            // (An edge: its handle, at the column's right)
            show = Some(if focus == Some(cid) { (left, left + widths[k]) } else { (left + widths[k] - EDGE, left + widths[k] + EDGE) });
        }
        side.focused = focus_col.and(focus);
        for k in focus_col.map_or(0..0, |k| k.saturating_sub(1)..(k + 2).min(columns.len())) {
            let (cid, eid) = column_ids(k);
            for (asked, edge) in [(cid, false), (eid, true)] {
                if self.take_access_request(asked, |a| matches!(a, AccessAction::ScrollIntoView)).is_some() {
                    let left = left_of(&widths, k);
                    show = Some(if edge { (left + widths[k] - EDGE, left + widths[k] + EDGE) } else { (left, left + widths[k]) });
                }
            }
        }
        if let Some((left, right)) = show {
            // (Before anything is drawn: this frame draws it there)
            side.offset = clamp_offset(offset_showing(side.offset, left, right, view_w) as f64, max_side(&widths)) as f32;
        }

        // The header
        let hh = theme.row_height + 2.0;
        let header = self.allocate(vec2(w, hh));
        self.paint_rect(header, theme.header_bg, theme.radius);
        let header_row = id.with("header");
        self.with_access_parent(id, |ui| {
            ui.access_node(header_row, header, Role::Row, "");
        });
        let mut x = header.min.x - side.offset;
        let saved_clip = self.clip;
        let header_clip = self.clip.intersect(&Rect::from_min_size(header.min, vec2(view_w, hh)));
        // (Only the headers that can be seen are drawn and take the pointer: their edges reach
        // half a handle past them)
        let (seen_left, seen_right) = seen_span(header_clip);
        // (Tab stops out of view are reachable only while the header row is, or can be scrolled
        // to up and down)
        let header_reachable = !self.hidden(header) || self.revealable(header);
        let beside_focus = |k: usize| focus_col.is_some_and(|f| k + 1 >= f && k <= f + 1);
        let mut key_resized = false;
        // A header being dragged (its place, and where the pointer is), let go of this frame,
        // and one moved with the keys (from, to before)
        let mut dragging: Option<(usize, f32)> = None;
        let mut dropped = false;
        let mut keyed_move: Option<(usize, usize)> = None;
        self.clip = header_clip;
        for (k, c) in columns.iter().enumerate() {
            let cid = id.with(("column", c.id));
            let cell_rect = Rect::from_min_size(vec2(x, header.min.y), vec2(widths[k], hh));
            let eid = cid.with("edge");
            // A header out of sight is passed over, unless it or its edge is held, or it's the focused
            // column or one beside it
            let held = self.ctx.memory.active == Some(eid) || self.ctx.memory.active == Some(cid) || beside_focus(k);
            let out_of_sight = cell_rect.max.x + EDGE * 0.5 <= seen_left || cell_rect.min.x >= seen_right;
            if !held && out_of_sight {
                x += widths[k];
                continue;
            }
            // The right edge first, so it wins the pointer over the header. A Tab stop after its
            // header (placed after it, below), moved with Left and Right (Shift for finer
            // steps) while focused
            let edge = Rect::from_min_max(vec2(cell_rect.max.x - EDGE * 0.5, header.min.y), vec2(cell_rect.max.x + EDGE * 0.5, header.max.y));
            let er = self.interact(edge, eid, Sense::DRAG);
            if er.pressed {
                self.ctx.state::<SizeState>(cid).drag_start = widths[k];
            }
            let mut width = widths[k];
            // (Only a primary drag: its press set where it started. Let go too: the pointer can
            // move in the frame it's let go)
            if er.primary_held()
                && let Some(p) = self.pointer() {
                    width = self.ctx.state::<SizeState>(cid).drag_start + p.x - self.ctx.memory.drag_origin.x;
                }
            let m = self.modifiers();
            // (With Alt, Ctrl or Command, the app's shortcuts)
            if er.has_focus && !(m.command || m.ctrl || m.alt) {
                let step = if m.shift { 1.0 } else { 10.0 };
                // (Each press in the order made)
                let ours = |e: &crate::input::InputEvent| matches!(e, crate::input::InputEvent::Key(Key::Left | Key::Right));
                while let Some(crate::input::InputEvent::Key(k)) = self.take_event(ours) {
                    width += if k == Key::Left { -step } else { step };
                    key_resized = true;
                }
            }
            // (A disabled table's columns aren't resized)
            let asked = self.take_access_request(eid, |a| matches!(a, AccessAction::Increment | AccessAction::Decrement | AccessAction::SetNumber(_) | AccessAction::SetValue(_)));
            match asked {
                Some(AccessAction::Increment) => width += 10.0,
                Some(AccessAction::Decrement) => width -= 10.0,
                Some(AccessAction::SetNumber(v)) => width = finite(v as f32).unwrap_or(width),
                Some(AccessAction::SetValue(v)) => width = v.trim().parse().ok().and_then(finite).unwrap_or(width),
                _ => {}
            }
            width = column_width(width, least_width(c));
            if width != widths[k] {
                widths[k] = width;
                self.ctx.state::<SizeState>(cid).set(width);
                out.resized = true;
            }
            if er.hovered || er.is_pointer_down {
                self.set_cursor_icon(CursorIcon::ResizeHorizontal);
            }
            let cell_rect = Rect::from_min_size(vec2(x, header.min.y), vec2(widths[k], hh));
            let sense = match (c.sortable, c.movable) {
                (true, true) => Sense::DRAG_TAB,
                (true, false) => Sense::CLICK,
                (false, true) => Sense::DRAG,
                (false, false) => Sense::HOVER,
            };
            let mut hr = self.interact(Rect::from_min_max(cell_rect.min, vec2(cell_rect.max.x - EDGE * 0.5, cell_rect.max.y)), cid, sense);
            // Dragged to another place (a drag isn't a click: it doesn't sort)
            if c.movable && self.press_dragged(&mut hr) {
                self.set_cursor_icon(CursorIcon::Grabbing);
                if let Some(p) = self.pointer() {
                    dragging = Some((k, p.x));
                }
                if hr.drag_released {
                    dropped = true;
                }
            }
            // Ctrl+Shift+Left and Right move the focused header's column a place
            let m = self.modifiers();
            if c.movable && hr.has_focus && m.shift && (m.ctrl || m.command) && !m.alt {
                let ours = |e: &crate::input::InputEvent| matches!(e, crate::input::InputEvent::Key(Key::Left | Key::Right));
                while let Some(crate::input::InputEvent::Key(key)) = self.take_event(ours) {
                    keyed_move = Some(if key == Key::Left { (k, k.saturating_sub(1)) } else { (k, k + 2) });
                }
            }
            self.tab_stop(eid, edge);
            // The focused column and those beside it: Tab reaches them though out of sight
            // (they're scrolled to then)
            if beside_focus(k) && header_reachable {
                self.ctx.memory.hidden_stops.remove(&cid);
                self.ctx.memory.hidden_stops.remove(&eid);
            }
            let sorted = sort.as_ref().filter(|s| s.column == c.id).map(|s| s.direction);
            if c.sortable && hr.clicked {
                let direction = sorted.map(|d| d.reversed()).unwrap_or(SortDirection::Ascending);
                *sort = Some(TableSort { column: c.id.to_string(), direction });
                out.sort_changed = true;
            }
            let sorted = sort.as_ref().filter(|s| s.column == c.id).map(|s| s.direction);
            if hr.hovered && c.sortable {
                self.paint_rect(cell_rect, theme.button.hovered.bg, theme.radius);
                self.set_cursor_icon(CursorIcon::PointingHand);
            }
            // Its title and sort mark, cut off at its edge
            let mark = if sorted.is_some() { theme.text_size * 0.5 + 6.0 } else { 0.0 };
            let (g, _) = self.layout_text_fitted(c.title, theme.text_size, cell_rect.width() - 12.0 - EDGE * 0.5 - mark);
            let ty = cell_rect.center().y - g.size.y * 0.5;
            self.clip = header_clip.intersect(&Rect::from_min_max(cell_rect.min, vec2(cell_rect.max.x - EDGE * 0.5, cell_rect.max.y)));
            self.paint_galley(vec2(cell_rect.min.x + 6.0, ty), &g, theme.strong_text);
            if let Some(d) = sorted {
                let a = theme.text_size * 0.5;
                let tri = Rect::from_min_size(vec2(cell_rect.min.x + 6.0 + g.size.x + 6.0, cell_rect.center().y - a * 0.5), vec2(a, a));
                self.paint_triangle(tri, theme.weak_text, if d == SortDirection::Ascending { 3 } else { 1 });
            }
            self.clip = header_clip;
            let line = Rect::from_min_size(vec2(cell_rect.max.x - 1.0, header.min.y + 4.0), vec2(1.0, hh - 8.0));
            self.paint_rect(line, if er.hovered || er.is_pointer_down { theme.accent } else { theme.separator }, 0.0);
            self.with_access_parent(header_row, |ui| {
                let n = ui.access(&hr, Role::ColumnHeader, c.title);
                n.rect = cell_rect;
                n.sort = sorted;
                n.position = Some((k as u32 + 1, columns.len() as u32));
                let label = format!("Resize {}", c.title);
                let n = ui.access(&er, Role::Splitter, &label);
                n.value = Some(format!("{}", widths[k].round()));
                n.numeric = Some(Numeric { value: widths[k] as f64, min: Some(least_width(c) as f64), max: Some(MAX_COLUMN_WIDTH as f64), step: Some(10.0) });
            });
            x += widths[k];
        }
        // Where a dragged header would go: before the column whose middle is past the pointer
        if let Some((from, px)) = dragging {
            let mut left = header.min.x - side.offset;
            let mut to = widths.len();
            for (k, &cw) in widths.iter().enumerate() {
                if px < left + cw * 0.5 {
                    to = k;
                    break;
                }
                left += cw;
            }
            if dropped {
                keyed_move = Some((from, to));
            } else if moved_order(self_columns, &given, from, to).is_some() {
                // (A line where it would go)
                let x = header.min.x - side.offset + widths[..to].iter().sum::<f32>();
                self.paint_rect(Rect::from_min_max(vec2(x - 1.5, header.min.y), vec2(x + 1.5, header.max.y)), theme.accent, 0.0);
            }
        }
        self.clip = saved_clip;
        if let Some((from, to)) = keyed_move
            && let Some(order) = moved_order(self_columns, &given, from, to.min(given.len())) {
                // (Shown in the new order from the rows on, this frame)
                let moved = given[from];
                let place = order.iter().position(|&k| k == moved).unwrap_or(from);
                let shown_w: Vec<f32> = order.iter().map(|k| widths[given.iter().position(|g| g == k).unwrap_or(0)]).collect();
                widths = shown_w;
                given = order;
                shown = given.iter().map(|&k| self_columns[k]).collect();
                self.ctx.state::<ColumnOrder>(order_id).ids = shown.iter().map(|c| c.id.to_string()).collect();
                out.reordered = true;
                // The moved column's header keeps focus, scrolled to
                let right = widths[..=place].iter().sum::<f32>();
                side.offset = offset_showing(side.offset, right - widths[place], right, view_w);
            }
        let columns = &shown[..];
        // A focused edge moved with the keys stays in view
        if key_resized && let Some(k) = focus_col {
            let right = left_of(&widths, k) + widths[k];
            side.offset = offset_showing(side.offset, right - EDGE, right + EDGE, view_w);
        }
        // (A column resized wider or narrower this frame)
        let max_side = max_side(&widths);
        side.offset = clamp_offset(side.offset as f64, max_side) as f32;
        let side_offset = side.offset;
        // (Cells stop where the header does, whether or not the rows have their scrollbar)
        let rows_right = start.x + view_w;

        // The rows: a virtual list whose rows are drawn as cells (above the sideways scrollbar)
        let side_bar = if max_side > 0.0 { bar_w + theme.item_spacing.y } else { 0.0 };
        // (Filling the height left, it's the height that could be seen before the header)
        let body_h = (table_h - hh - theme.item_spacing.y - side_bar).max(0.0);
        let opts = ListOptions { height: body_h, label: "", ..options };
        let body = id.with("body");
        let roles = ListRoles { list: Role::Group, row: Role::Row };
        let ncols = columns.len();
        let measured = opts.measured;
        // The columns that can be seen: those across the rows' width and in what's shown of it,
        // found once, so each row draws only their cells, however many columns there are
        let (seen_left, seen_right) = seen_span(self.clip.intersect(&Rect::from_min_max(vec2(start.x, f32::NEG_INFINITY), vec2(rows_right, f32::INFINITY))));
        let (mut first_col, mut first_x) = (ncols, start.x - side_offset);
        for (k, &cw) in widths.iter().enumerate() {
            if first_x + cw > seen_left {
                first_col = k;
                break;
            }
            first_x += cw;
        }
        // (Past the last column that can be seen)
        let mut end_col = first_col;
        let mut x = first_x;
        while end_col < ncols && x < seen_right {
            x += widths[end_col];
            end_col += 1;
        }
        // Measured rows are as tall as their tallest cell, those out of sight sideways too (or a
        // row's height would go by the scroll). The cells in view are laid out each frame;
        // those out of sight a few a frame (`MEASURE_BUDGET` over all the rows, never all of a
        // table thousands of columns wide), each row going on from the column it got to, and the
        // tallest found kept for the row while it's drawn. Frames are asked for until each row
        // drawn has been through all its columns once, which takes about (rows drawn × columns
        // out of sight) / `MEASURE_BUDGET` frames: while any row drawn hasn't, the rows that
        // have don't sweep again, so the budget isn't spent on the rows at the top again and
        // again. After that the sweeps go on with the frames there are, so a cell that grows or
        // shrinks is found, each frame from the row the last one's budget ran out in (`turn`),
        // so every row drawn sweeps in turn.
        let measure_id = id.with("measured");
        let mut cells = if measured { std::mem::take(self.ctx.state::<MeasuredCells>(measure_id)) } else { MeasuredCells::default() };
        if measured {
            let key = widths_key(&widths);
            // Rows that may hold other cells than they were measured with, or the same cells
            // wrapped at other widths, measure again. (Each keeps the height it had until then:
            // a row that's taller now grows as its cells are found, and one that's shorter
            // shrinks once a sweep says so.) Measurements go by a row's place, so each change
            // under a place has to be found: the app's version, the number of rows, the widths,
            // and what the last frame found (a sort, cells in view at another height, a row
            // swept again to another height).
            if cells.widths != key || cells.rows_total != opts.rows || cells.version != opts.version || std::mem::take(&mut cells.stale_next) {
                cells.stale();
            }
            (cells.widths, cells.rows_total, cells.version) = (key, opts.rows, opts.version);
            // (The app sorts its rows after this returns: what's measured this frame is the rows
            // before, so they're measured again next frame)
            cells.stale_next = out.sort_changed;
        }
        let frame = self.ctx.memory.frame;
        // (Where each column starts, from column 0's left)
        let lefts: Vec<f32> = if measured { widths.iter().scan(0.0f32, |at, &cw| { let l = *at; *at += cw; Some(l) }).collect() } else { Vec::new() };
        let mut budget = MEASURE_BUDGET;
        let mut unswept = false;
        // (The rows were seen to have changed: measured again from next frame)
        let mut changed = false;
        // (Rows that have been through their columns sweep again only once every row has)
        let resweep = !cells.unswept;
        // (Rows drawn so far this frame, and the place among them of the row the budget ran out in)
        let (mut place, mut ran_out) = (0usize, None);
        out.list = self.with_access_parent(id, |ui| {
            ui.list_core(body, &opts, roles, selection, &mut |ui: &mut Ui, row| {
                let top = ui.cursor();
                // (Column 0's left)
                let left = row.rect.min.x - side_offset;
                // Every other row a shade apart, under its cells (a row chosen keeps the list's highlight)
                let rows_rect = Rect::from_min_max(row.rect.min, vec2(rows_right, row.rect.max.y));
                if row.index % 2 == 1 && !row.selected {
                    ui.paint_rect(rows_rect, stripe(&theme), 0.0);
                }
                // Lays out cell `k` at `x`, drawn when `seen` (otherwise only measured), and
                // returns its bottom (none when it has nothing in it)
                let mut lay = |ui: &mut Ui, k: usize, x: f32, seen: bool| -> Option<f32> {
                    let cw = widths[k];
                    let rect = Rect::from_min_max(vec2(x, row.rect.min.y), vec2(x + cw, row.rect.max.y));
                    // (By the column, not its place, so what a cell keeps stays with it when columns move)
                    let cell_id = ui.id.with(("cell", given[k]));
                    if seen {
                        ui.access_node(cell_id, rect, Role::Cell, "");
                    }
                    let inner = Rect::from_min_max(vec2(rect.min.x + 6.0, top.y), vec2(rect.max.x - 4.0, top.y + 1e5));
                    let used = {
                        let mut child = ui.child_ui(inner, Direction::Vertical);
                        // (Out of sight: laid out to be measured, nothing of it drawn or reached)
                        child.clip = if seen { child.clip.intersect(&Rect::from_min_max(vec2(rect.min.x, child.clip.min.y), vec2((rect.max.x - 2.0).min(rows_right), child.clip.max.y))) } else { Rect::NOTHING };
                        child.id = cell_id.with("ui");
                        child.access_parent = cell_id;
                        cell(&mut child, &TableCell { row: row.index, column: given[k], selected: row.selected, rect });
                        child.used_rect()
                    };
                    if seen {
                        let label = leaf_text(ui, cell_id);
                        if let Some(n) = ui.access_get(cell_id) {
                            n.label = label;
                            n.position = Some((k as u32 + 1, ncols as u32));
                        }
                    }
                    (used.height() > 0.0).then_some(used.max.y)
                };
                let mut bottom = top.y;
                let mut x = left + (first_x - (start.x - side_offset));
                for (k, &cw) in widths.iter().enumerate().take(end_col).skip(first_col) {
                    if let Some(b) = lay(ui, k, x, true) {
                        bottom = bottom.max(b);
                    }
                    x += cw;
                }
                if measured {
                    let m = cells.rows.entry(row.index).or_default();
                    m.frame = frame;
                    // (Its cells in view, the same columns as last frame at another height: other
                    // cells, so the rows changed under their places)
                    let seen = bottom - top.y;
                    if m.seen.is_some_and(|(a, b, h)| (a, b) == (first_col, end_col) && (h - seen).abs() > 0.5) {
                        changed = true;
                    }
                    m.seen = Some((first_col, end_col, seen));
                    m.sweep = m.sweep.max(seen);
                    let again = m.swept;
                    let at = place;
                    place += 1;
                    // (A row through its columns once waits for the others before going again,
                    // and then sweeps in its turn)
                    if (resweep && at >= cells.turn) || !m.swept {
                        // (Laid out only to be measured: none of it goes to a screen reader)
                        let nodes = ui.ctx.access.len();
                        let mut k = m.next;
                        while k < ncols {
                            if (first_col..end_col).contains(&k) {
                                // (In view, so measured above)
                                k = end_col;
                                continue;
                            }
                            if budget == 0 {
                                ran_out = ran_out.or(Some(at));
                                break;
                            }
                            budget -= 1;
                            let x = left + lefts[k];
                            if let Some(b) = lay(ui, k, x, false) {
                                m.sweep = m.sweep.max(b - top.y);
                            }
                            k += 1;
                        }
                        ui.ctx.access.truncate(nodes);
                        // (Swept again, it came out another height, taller as soon as a cell is,
                        // shorter once the sweep is done: its cells out of sight changed, and
                        // other rows' may have, so they're all measured again. This row is drawn
                        // at its height now already.)
                        if again && (m.sweep > m.tallest + 0.5 || (k >= ncols && m.sweep < m.tallest - 0.5)) {
                            changed = true;
                        }
                        if k >= ncols {
                            (m.tallest, m.sweep, m.swept, k) = (m.sweep, 0.0, true, 0);
                        }
                        m.next = k;
                    }
                    unswept |= !m.swept;
                    // (A measured row is as tall as its tallest cell)
                    bottom = bottom.max(top.y + m.height());
                }
                // The detail under its row, across the rows' width
                if let Some((at, draw)) = detail.as_mut()
                    && *at == row.index
                {
                    let area = Rect::from_min_max(vec2(row.rect.min.x + 6.0, bottom + 4.0), vec2(rows_right - 4.0, bottom + 1e5));
                    let detail_id = ui.id.with("detail");
                    let used = {
                        let mut child = ui.child_ui(area, Direction::Vertical);
                        child.clip = child.clip.intersect(&Rect::from_min_max(vec2(row.rect.min.x, child.clip.min.y), vec2(rows_right, child.clip.max.y)));
                        child.id = detail_id;
                        draw(&mut child);
                        child.used_rect()
                    };
                    bottom = bottom.max(used.max.y + 4.0);
                }
                // Its cells' borders: a line between each column, and one under the row
                let line = theme.separator;
                let mut x = left + (first_x - (start.x - side_offset));
                for &cw in widths.iter().take(end_col).skip(first_col) {
                    x += cw;
                    if x < rows_right - 0.5 {
                        ui.paint_rect(Rect::from_min_max(vec2(x - 0.5, rows_rect.min.y), vec2(x + 0.5, rows_rect.max.y)), line, 0.0);
                    }
                }
                ui.paint_rect(Rect::from_min_max(vec2(rows_rect.min.x, rows_rect.max.y - 1.0), rows_rect.max), line, 0.0);
                ui.reserve(Rect::from_min_max(top, vec2(top.x + 1.0, bottom)));
            })
        });
        if measured {
            // (Rows not drawn this frame go once there are many: their cells are measured again
            // when they're back)
            if cells.rows.len() > MEASURE_ROWS_KEPT {
                cells.rows.retain(|_, m| m.frame == frame);
            }
            cells.stale_next |= changed;
            if unswept || cells.stale_next {
                self.ctx.output.needs_repaint = true;
            }
            cells.unswept = unswept;
            // (Sweeping again: on from the row the budget ran out in, or from the top once every
            // row had its turn)
            cells.turn = if resweep { ran_out.unwrap_or(0) } else { 0 };
            *self.ctx.state::<MeasuredCells>(measure_id) = cells;
        }

        // The sideways scrollbar
        if max_side > 0.0 {
            let track = self.allocate(vec2(view_w, bar_w));
            let (mut offset, mut drag_start) = (side.offset as f64, side.drag_start as f64);
            let tr = self.scrollbar(side_id, track, true, columns_w(&widths) as f64, &mut offset, &mut drag_start);
            (side.offset, side.drag_start) = (offset as f32, drag_start as f32);
            self.with_access_parent(id, |ui| {
                let n = ui.access(&tr, Role::ScrollBar, "Scroll sideways");
                n.numeric = Some(Numeric { value: side.offset as f64, min: Some(0.0), max: Some(max_side as f64), step: None });
            });
        }
        *self.ctx.state::<SideScroll>(side_id) = side;
        let used = self.used_rect();
        // The table's border, round its header and rows
        let rows_bottom = out.list.response.rect.max.y.max(header.max.y);
        self.paint_stroke(Rect::from_min_max(start, vec2(rows_right, rows_bottom)), theme.separator, theme.radius, 1.0);
        self.set_access_rect(id, Rect::from_min_max(start, vec2(start.x + w, used.max.y)));
        out
    }
}

/// The shade every other row of a table is drawn on: the text's colour over the rows, faintly.
pub(crate) fn stripe(theme: &crate::theme::Theme) -> crate::geom::Color {
    theme.text.alpha(0.05)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::Harness;
    use crate::input::{Key, Modifiers};
    use std::cell::Cell;

    struct Files {
        names: Vec<String>,
        sizes: Vec<u64>,
        sort: Option<TableSort>,
        sel: Selection,
    }

    /// Every column's width kept, the user's or not, by id.
    fn column_sizes<S>(h: &mut Harness<S>) -> Vec<(u64, f32)> {
        h.ctx().memory.data.iter().filter_map(|(id, d)| d.downcast_ref::<SizeState>().map(|s| (id.0, s.size))).collect()
    }

    fn files(n: usize) -> Files {
        Files { names: (0..n).map(|i| format!("file{i:05}")).collect(), sizes: (0..n).map(|i| ((i * 7919) % 1000) as u64).collect(), sort: None, sel: Selection::new() }
    }

    fn app(s: &mut Files, ui: &mut Ui, drawn: &Cell<usize>) -> TableResponse {
        let cols = [Column::new("name", "Name", 200.0), Column::new("size", "Size", 100.0), Column::new("note", "Note", 120.0).unsortable()];
        let r = ui.table("files", ListOptions::new("Changed files", s.names.len()).height(300.0), &cols, &mut s.sort, &mut s.sel, |ui, c| {
            drawn.set(drawn.get() + 1);
            match c.column {
                0 => ui.label(&s.names[c.row]),
                1 => ui.label(&s.sizes[c.row].to_string()),
                _ => ui.label("-"),
            };
        });
        if r.sort_changed
            && let Some(sort) = &s.sort {
                // The app sorts its rows as the table says
                let mut order: Vec<usize> = (0..s.names.len()).collect();
                match sort.column.as_str() {
                    "name" => order.sort_by(|a, b| s.names[*a].cmp(&s.names[*b])),
                    _ => order.sort_by_key(|&i| (s.sizes[i], i)),
                }
                if sort.direction == SortDirection::Descending {
                    order.reverse();
                }
                s.names = order.iter().map(|&i| s.names[i].clone()).collect();
                s.sizes = order.iter().map(|&i| s.sizes[i]).collect();
            }
        r
    }

    fn first_row(h: &Harness<Files>) -> String {
        h.all(Role::Row).into_iter().find(|r| r.position.is_some_and(|p| p.0 == 1)).map(|r| r.label).unwrap_or_default()
    }

    #[test]
    fn columns_are_shown_in_the_order_kept_and_fixed_ones_keep_their_place() {
        let cols = [Column::new("a", "A", 50.0), Column::new("b", "B", 50.0), Column::new("c", "C", 50.0).fixed(), Column::new("d", "D", 50.0)];
        let ids = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(shown_order(&cols, &[]), [0, 1, 2, 3]);
        assert_eq!(shown_order(&cols, &ids(&["d", "b", "a"])), [3, 1, 2, 0], "the fixed column in its own place");
        // Columns not named (new ones) come after; names of columns gone are passed over
        assert_eq!(shown_order(&cols, &ids(&["gone", "b"])), [1, 0, 2, 3]);
        // A move puts the column before the one at the place given
        assert_eq!(moved_order(&cols, &[0, 1, 2, 3], 0, 2), Some(vec![1, 0, 2, 3]));
        assert_eq!(moved_order(&cols, &[0, 1, 2, 3], 3, 0), None, "it would shift the fixed column");
        assert_eq!(moved_order(&cols, &[0, 1, 2, 3], 0, 4), None, "past the fixed column too");
        assert_eq!(moved_order(&cols, &[0, 1, 2, 3], 1, 1), None, "nothing moves");
        assert_eq!(moved_order(&cols, &[0, 1, 2, 3], 2, 0), None, "a fixed column isn't moved");
    }

    #[test]
    fn a_header_dragged_past_another_moves_its_column_without_sorting() {
        let drawn = Cell::new(0usize);
        let mut h = Harness::new_state(|ui, s: &mut Files| { app(s, ui, &drawn); }, files(5));
        h.step();
        assert_eq!(first_row(&h), "file00000 0 -");
        // Name dragged to past Size's middle
        h.drag(Role::ColumnHeader, "Name", vec2(170.0, 0.0));
        assert_eq!(first_row(&h), "0 file00000 -", "each cell drawn with its own column");
        assert_eq!(h.get(Role::ColumnHeader, "Name").position, Some((2, 3)));
        assert_eq!(h.get(Role::ColumnHeader, "Size").position, Some((1, 3)));
        assert_eq!(h.state().sort, None, "a drag isn't a click");
        // Its width goes with it
        assert_eq!(h.get(Role::Splitter, "Resize Name").numeric.unwrap().value, 200.0);
        // Kept, to be restored in another run
        let saved = h.ctx().saved_column_orders();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].1, ["size", "name", "note"]);
        let mut next = Harness::new_state(|ui, s: &mut Files| { app(s, ui, &drawn); }, files(5));
        next.ctx().restore_column_orders(&saved);
        next.step();
        assert_eq!(first_row(&next), "0 file00000 -");
        // A click still sorts
        h.click(Role::ColumnHeader, "Name");
        assert!(h.state().sort.is_some());
    }

    #[test]
    fn a_focused_header_moves_its_column_with_ctrl_shift_and_the_arrows() {
        let drawn = Cell::new(0usize);
        let mut h = Harness::new_state(|ui, s: &mut Files| { app(s, ui, &drawn); }, files(5));
        h.focus(Role::ColumnHeader, "Size");
        let ctrl_shift = Modifiers { ctrl: true, shift: true, ..Modifiers::NONE };
        h.shortcut(ctrl_shift, Key::Left);
        assert_eq!(first_row(&h), "0 file00000 -");
        assert_eq!(h.focused().map(|n| n.label), Some("Size".to_string()), "focus stays on it");
        h.shortcut(ctrl_shift, Key::Left);
        assert_eq!(first_row(&h), "0 file00000 -", "already first");
        h.shortcut(ctrl_shift, Key::Right);
        h.shortcut(ctrl_shift, Key::Right);
        assert_eq!(first_row(&h), "file00000 - 0", "to the end");
        assert_eq!(h.state().sort, None);
    }

    #[test]
    fn a_big_table_draws_only_the_rows_in_view() {
        let drawn = Cell::new(0usize);
        let mut h = Harness::new_state(|ui, s: &mut Files| { app(s, ui, &drawn); }, files(100_000));
        drawn.set(0);
        h.step();
        assert!(drawn.get() <= 3 * 13, "three cells for each row in view: {}", drawn.get());
        let rows: Vec<_> = h.all(Role::Row).into_iter().filter(|r| r.position.is_some()).collect();
        assert_eq!(rows[0].position, Some((1, 100_000)));
        assert_eq!(rows[0].label, "file00000 0 -");
        let cells = h.tree().get(rows[0].id).unwrap().children.clone();
        let cells: Vec<_> = cells.iter().map(|c| h.tree().get(*c).unwrap().clone()).collect();
        assert_eq!(cells.iter().map(|c| c.role).collect::<Vec<_>>(), vec![Role::Cell; 3]);
        assert_eq!(cells[0].label, "file00000");
        assert_eq!(h.all(Role::ColumnHeader).iter().map(|c| c.label.as_str()).collect::<Vec<_>>(), vec!["Name", "Size", "Note"]);
    }

    #[test]
    fn headers_sort_ascending_then_descending() {
        let drawn = Cell::new(0usize);
        let mut h = Harness::new_state(|ui, s: &mut Files| { app(s, ui, &drawn); }, files(50));
        h.click(Role::ColumnHeader, "Size");
        assert_eq!(h.state().sort, Some(TableSort { column: "size".into(), direction: SortDirection::Ascending }));
        assert_eq!(h.get(Role::ColumnHeader, "Size").sort, Some(SortDirection::Ascending));
        assert!(h.get(Role::ColumnHeader, "Name").sort.is_none());
        let sizes = h.state().sizes.clone();
        assert!(sizes.windows(2).all(|w| w[0] <= w[1]));
        h.click(Role::ColumnHeader, "Size");
        assert_eq!(h.get(Role::ColumnHeader, "Size").sort, Some(SortDirection::Descending));
        assert!(h.state().sizes.windows(2).all(|w| w[0] >= w[1]));
        h.click(Role::ColumnHeader, "Name");
        assert_eq!(h.get(Role::ColumnHeader, "Name").sort, Some(SortDirection::Ascending), "another column starts ascending");
        assert!(first_row(&h).starts_with("file00000"));
        h.click(Role::ColumnHeader, "Note");
        assert_eq!(h.state().sort.as_ref().map(|s| s.column.as_str()), Some("name"), "an unsortable column doesn't sort");
    }

    #[test]
    fn columns_resize_by_their_edges_and_keep_their_widths() {
        let drawn = Cell::new(0usize);
        let mut h = Harness::new_state(|ui, s: &mut Files| { app(s, ui, &drawn); }, files(10));
        let width = |h: &Harness<Files>| h.get(Role::Splitter, "Resize Name").numeric.unwrap().value;
        assert_eq!(width(&h), 200.0);
        h.drag(Role::Splitter, "Resize Name", vec2(60.0, 0.0));
        assert_eq!(width(&h), 260.0);
        h.drag(Role::Splitter, "Resize Name", vec2(-1000.0, 0.0));
        assert_eq!(width(&h), 30.0, "no narrower than its least");
        h.request(Role::Splitter, "Resize Name", AccessAction::Increment);
        assert_eq!(width(&h), 40.0);
        let saved = h.ctx().saved_sizes();
        let mut next = Harness::new_state(|ui, s: &mut Files| { app(s, ui, &drawn); }, files(10));
        next.ctx().restore_sizes(&saved);
        next.step();
        assert_eq!(width(&next), 40.0, "widths kept by id");
    }

    #[test]
    fn a_column_follows_the_width_the_app_gives_until_the_user_resizes_it() {
        let mut h = Harness::new_state(|ui, s: &mut (f32, Files)| {
            let cols = [Column::new("a", "A", s.0), Column::new("b", "B", 100.0)];
            ui.table("t", ListOptions::new("Tab", 5).height(200.0), &cols, &mut s.1.sort, &mut s.1.sel, |ui, c| {
                ui.label(&format!("c{}{}", c.row, c.column));
            });
        }, (100.0, files(5)));
        let width = |h: &Harness<(f32, Files)>| h.get(Role::Splitter, "Resize A").numeric.unwrap().value;
        assert_eq!(width(&h), 100.0);
        h.state_mut().0 = 150.0;
        h.step();
        assert_eq!(width(&h), 150.0, "the app's new width");
        // (Under the least, as the least, and still the app's)
        h.state_mut().0 = 1.0;
        h.step();
        h.state_mut().0 = 120.0;
        h.step();
        assert_eq!(width(&h), 120.0);
        assert!(h.ctx().saved_sizes().is_empty(), "nothing the user chose");
        h.request(Role::Splitter, "Resize A", AccessAction::Increment);
        assert_eq!(width(&h), 130.0);
        h.state_mut().0 = 90.0;
        h.step();
        assert_eq!(width(&h), 130.0, "the user's width");
        assert_eq!(h.ctx().saved_sizes().len(), 1);
    }

    #[test]
    fn widths_that_are_not_numbers_are_refused() {
        let drawn = Cell::new(0usize);
        let mut h = Harness::new_state(|ui, s: &mut Files| { app(s, ui, &drawn); }, files(10));
        let width = |h: &Harness<Files>| h.get(Role::Splitter, "Resize Name").numeric.unwrap().value;
        for v in [f64::INFINITY, f64::NAN, f64::NEG_INFINITY] {
            h.request(Role::Splitter, "Resize Name", AccessAction::SetNumber(v));
            assert_eq!(width(&h), 200.0, "{v}");
        }
        h.request(Role::Splitter, "Resize Name", AccessAction::SetValue("inf".into()));
        assert_eq!(width(&h), 200.0, "typed infinity");
        assert!(h.query(Role::ScrollBar, "Scroll sideways").is_none(), "no sideways scrolling for an infinite width");
        let id = column_sizes(&mut h).into_iter().find(|s| s.1 == 200.0).unwrap().0;
        h.ctx().restore_sizes(&[(id, f32::INFINITY)]);
        h.step();
        assert_eq!(width(&h), 200.0, "a saved infinity isn't restored");
        h.request(Role::Splitter, "Resize Name", AccessAction::SetNumber(150.0));
        assert_eq!(width(&h), 150.0);
    }

    #[test]
    fn rows_are_chosen_with_the_mouse_and_arrow_keys() {
        let drawn = Cell::new(0usize);
        let mut h = Harness::new_state(|ui, s: &mut Files| { app(s, ui, &drawn); }, files(200));
        // (Row 3's size is 3 * 7919 % 1000)
        h.click(Role::Row, "file00003 757 -");
        assert_eq!(h.state().sel.first(), Some(3));
        h.press(Key::Down);
        assert_eq!(h.state().sel.first(), Some(4));
        h.press(Key::End);
        assert_eq!(h.state().sel.first(), Some(199));
        let last = h.all(Role::Row).into_iter().find(|r| r.position == Some((200, 200))).unwrap();
        assert!(last.selected == Some(true) && !last.offscreen);
    }

    #[test]
    fn a_wide_table_scrolls_sideways_header_and_rows_together() {
        let mut h = Harness::new_state(
            |ui, s: &mut Files| {
                let cols = [Column::new("name", "Name", 200.0), Column::new("size", "Size", 200.0), Column::new("kind", "Kind", 200.0)];
                ui.table("wide", ListOptions::new("Wide", s.names.len()).height(200.0), &cols, &mut s.sort, &mut s.sel, |ui, c| {
                    ui.label(&format!("{} {}", c.column, s.names[c.row]));
                });
            },
            files(20),
        );
        h.set_size(vec2(300.0, 400.0));
        // (Headers out of sight aren't drawn, so a screen reader doesn't get them)
        let hidden = |h: &Harness<Files>, title: &str| h.query(Role::ColumnHeader, title).is_none_or(|n| n.offscreen);
        assert!(hidden(&h, "Kind"), "past the view");
        assert!(!hidden(&h, "Name"));
        assert!(h.get(Role::ScrollBar, "Scroll sideways").numeric.is_some());
        // Shift and the wheel scroll it sideways, all the way to the last column
        let view = h.get(Role::Table, "Wide").rect;
        h.hold(Modifiers::SHIFT).scroll_at(view.center(), vec2(0.0, -1000.0)).hold(Modifiers::NONE);
        assert!(hidden(&h, "Name"));
        h.click(Role::ColumnHeader, "Kind");
        assert_eq!(h.state().sort.as_ref().map(|s| s.column.as_str()), Some("kind"), "its header can be clicked");
        // The rows went with the header: a click on a row's last cell chooses the row
        let kind = h.get(Role::ColumnHeader, "Kind").rect;
        let row = h.all(Role::Row).into_iter().find(|r| r.position == Some((2, 20))).unwrap().rect;
        h.click_at(vec2(kind.center().x, row.center().y));
        assert_eq!(h.state().sel.first(), Some(1));
        // (Its cells in sight: the Kind column's is the last)
        let cells = h.all(Role::Row).into_iter().find(|r| r.position == Some((2, 20))).unwrap().children;
        let cell = h.tree().get(*cells.last().unwrap()).unwrap().clone();
        assert_eq!(cell.label, "2 file00001");
        assert!(cell.rect.contains(vec2(kind.center().x, row.center().y)), "under its header");
        // The wheel sideways scrolls it back
        h.scroll_at(view.center(), vec2(1000.0, 0.0));
        assert!(!hidden(&h, "Name"));
        assert!(hidden(&h, "Kind"));
    }

    #[test]
    fn columns_that_fit_only_under_the_rows_scrollbar_can_be_scrolled_to() {
        // The columns fill the table's whole width, but the rows' scrollbar takes some of it
        let fill = Cell::new(0.0f32);
        let mut h = Harness::new_state(
            |ui, s: &mut Files| {
                if fill.get() == 0.0 {
                    fill.set(ui.available_width());
                }
                let cols = [Column::new("name", "Name", 200.0), Column::new("kind", "Kind", fill.get() - 204.0)];
                ui.table("t", ListOptions::new("Fits", s.names.len()).height(200.0), &cols, &mut s.sort, &mut s.sel, |ui, c| {
                    ui.label(&format!("{} {}", c.column, s.names[c.row]));
                });
            },
            files(100),
        );
        h.step();
        let bar = h.get(Role::ScrollBar, "Scroll sideways").numeric.expect("a sideways scrollbar");
        assert!(bar.max.unwrap() > 0.0);
        let view = h.get(Role::Table, "Fits").rect;
        h.hold(Modifiers::SHIFT).scroll_at(view.center(), vec2(0.0, -1000.0)).hold(Modifiers::NONE);
        let bar = h.get(Role::ScrollBar, "Scroll sideways").numeric.unwrap();
        assert_eq!(Some(bar.value), bar.max, "scrolled to the last column's end");
    }

    #[test]
    fn a_disabled_tables_columns_are_not_resized_by_a_screen_reader() {
        let drawn = Cell::new(0usize);
        let mut h = Harness::new_state(|ui, s: &mut (Files, bool)| {
            let on = s.1;
            ui.add_enabled(on, |ui| { app(&mut s.0, ui, &drawn); });
        }, (files(10), false));
        h.request(Role::Splitter, "Resize Name", AccessAction::Increment);
        assert_eq!(h.get(Role::Splitter, "Resize Name").numeric.unwrap().value, 200.0);
        h.state_mut().1 = true;
        h.request(Role::Splitter, "Resize Name", AccessAction::Increment);
        assert_eq!(h.get(Role::Splitter, "Resize Name").numeric.unwrap().value, 210.0, "enabled, it is");
    }

    /// A drag with the secondary button from `from` to `to`, a frame for each step.
    fn right_drag<S>(h: &mut Harness<S>, from: crate::geom::Vec2, to: crate::geom::Vec2) {
        use crate::input::{ButtonState, UiInput};
        h.hover_at(from);
        h.run(UiInput { pointer: Some(from), secondary: ButtonState { down: true, pressed: true, released: false }, ..Default::default() });
        h.run(UiInput { pointer: Some(to), secondary: ButtonState { down: true, pressed: false, released: false }, ..Default::default() });
        h.run(UiInput { pointer: Some(to), secondary: ButtonState { down: false, pressed: false, released: true }, ..Default::default() });
        h.step();
    }

    /// The pointer can move in the frame the button is let go, with no held frame since the
    /// press: a column's edge goes there too.
    #[test]
    fn a_column_edge_let_go_in_the_frame_after_its_press_follows_the_move() {
        let mut h = Harness::new_state(
            |ui, s: &mut Files| {
                let cols = [Column::new("name", "Name", 200.0), Column::new("size", "Size", 200.0)];
                ui.table("files", ListOptions::new("Files", s.names.len()).height(200.0), &cols, &mut s.sort, &mut s.sel, |ui, c| {
                    ui.label(&format!("{} {}", c.column, s.names[c.row]));
                });
            },
            files(5),
        );
        h.step();
        let quick = |h: &mut Harness<_>, from: crate::geom::Vec2, to: crate::geom::Vec2| {
            use crate::input::{ButtonState, UiInput};
            h.hover_at(from);
            h.run(UiInput { pointer: Some(from), primary: ButtonState { down: true, pressed: true, released: false }, ..Default::default() });
            h.run(UiInput { pointer: Some(to), primary: ButtonState { down: false, pressed: false, released: true }, ..Default::default() });
            h.step();
        };
        let edge = h.get(Role::Splitter, "Resize Name").rect.center();
        quick(&mut h, edge, edge + vec2(40.0, 0.0));
        assert_eq!(h.get(Role::Splitter, "Resize Name").numeric.unwrap().value, 240.0);
    }

    #[test]
    fn a_right_button_drag_neither_resizes_columns_nor_scrolls_sideways() {
        let mut h = Harness::new_state(
            |ui, s: &mut Files| {
                let cols = [Column::new("name", "Name", 200.0), Column::new("size", "Size", 200.0), Column::new("kind", "Kind", 200.0)];
                ui.table("wide", ListOptions::new("Wide", s.names.len()).height(200.0), &cols, &mut s.sort, &mut s.sel, |ui, c| {
                    ui.label(&format!("{} {}", c.column, s.names[c.row]));
                });
            },
            files(20),
        );
        h.set_size(vec2(300.0, 400.0));
        let edge = h.get(Role::Splitter, "Resize Name").rect.center();
        right_drag(&mut h, edge, edge + vec2(40.0, 0.0));
        assert_eq!(h.get(Role::Splitter, "Resize Name").numeric.unwrap().value, 200.0, "the column keeps its width");
        // Scrolled sideways a little, then dragged with the right button on its scrollbar
        let view = h.get(Role::Table, "Wide").rect;
        h.scroll_at(view.center(), vec2(-30.0, 0.0));
        let before = h.get(Role::ScrollBar, "Scroll sideways").numeric.unwrap().value;
        assert!(before > 0.0);
        let bar = h.get(Role::ScrollBar, "Scroll sideways").rect;
        right_drag(&mut h, vec2(bar.min.x + 2.0, bar.center().y), vec2(bar.min.x + 60.0, bar.center().y));
        assert_eq!(h.get(Role::ScrollBar, "Scroll sideways").numeric.unwrap().value, before, "nor does it scroll");
    }

    #[test]
    fn a_detail_shows_under_its_row_and_pushes_the_rows_after_it_down() {
        use crate::harness::Harness;
        let columns = [Column::new("name", "Name", 120.0)];
        let draw = |ui: &mut Ui, detail: bool| {
            let mut sort = None;
            let mut selection = Selection::default();
            let mut more = |ui: &mut Ui| {
                ui.label("More about b");
                ui.label("And another line");
            };
            ui.table_with_detail("t", ListOptions::new("Things", 3), &columns, &mut sort, &mut selection, |ui, c| {
                ui.label(["a", "b", "c"][c.row]);
            }, detail.then_some((1usize, &mut more as &mut dyn FnMut(&mut Ui))));
        };
        let mut plain = Harness::new(|ui| draw(ui, false));
        plain.steps(2);
        let c_before = plain.get(Role::Label, "c").rect;
        assert!(plain.query(Role::Label, "More about b").is_none());
        let mut with = Harness::new(|ui| draw(ui, true));
        with.steps(2);
        let b = with.get(Role::Label, "b").rect;
        let more = with.get(Role::Label, "More about b").rect;
        let c = with.get(Role::Label, "c").rect;
        assert!(more.min.y >= b.max.y && c.min.y >= more.max.y, "b, then its detail, then c");
        assert!(c.min.y > c_before.min.y + 20.0, "the rows after it move down");
    }

    #[test]
    fn a_measured_rows_height_comes_from_cells_out_of_sight_sideways_too() {
        // Row 0's last cell is many lines tall, and starts out of sight to the right
        let mut h = Harness::new_state(
            |ui, s: &mut Files| {
                let cols = [Column::new("name", "Name", 200.0), Column::new("size", "Size", 200.0), Column::new("kind", "Kind", 200.0)];
                ui.table("tall", ListOptions::new("Tall", s.names.len()).height(150.0).measured(), &cols, &mut s.sort, &mut s.sel, |ui, c| {
                    let lines = if c.row == 0 && c.column == 2 { 12 } else { 1 };
                    for l in 0..lines {
                        ui.label(&format!("{} {} {l}", c.column, s.names[c.row]));
                    }
                });
            },
            files(20),
        );
        h.set_size(vec2(300.0, 400.0));
        h.steps(3);
        let second_hidden = |h: &Harness<Files>| h.all(Role::Row).into_iter().find(|r| r.position.is_some_and(|p| p.0 == 2)).is_none_or(|r| r.offscreen);
        assert!(second_hidden(&h), "row 0 fills the view");
        let view = h.get(Role::Table, "Tall").rect;
        h.scroll_at(view.center(), vec2(-1000.0, 0.0));
        h.steps(3);
        assert!(second_hidden(&h), "and still does, scrolled to its tall cell");
    }

    #[test]
    fn a_table_that_fits_has_no_sideways_scrollbar() {
        let drawn = Cell::new(0usize);
        let h = Harness::new_state(|ui, s: &mut Files| { app(s, ui, &drawn); }, files(10));
        assert!(h.query(Role::ScrollBar, "Scroll sideways").is_none());
    }

    #[test]
    fn columns_too_wide_to_add_up_still_scroll_sideways() {
        let resized = Cell::new(false);
        // (The widest a cell is drawn, in any frame)
        let widest = Cell::new(0.0f32);
        let mut h = Harness::new_state(|ui, s: &mut Files| {
            let cols = [Column::new("a", "A", 100.0), Column::new("b", "B", 100.0)];
            let r = ui.table("t", ListOptions::new("Tab", 5).height(200.0), &cols, &mut s.sort, &mut s.sel, |ui, c| {
                widest.set(widest.get().max(c.rect.width()));
                ui.label(&format!("c{}{}", c.row, c.column));
            });
            resized.set(resized.get() || r.resized);
        }, files(5));
        // Widths saved that add up to more than an f32 holds
        let big: Vec<(u64, f32)> = column_sizes(&mut h).iter().map(|s| (s.0, 2.0e38)).collect();
        h.ctx().restore_sizes(&big);
        h.step();
        assert!(!resized.get(), "restored, not resized by the user");
        let saved = h.ctx().saved_sizes();
        assert!(saved.iter().all(|s| s.1 <= 1.0e6), "kept as the widths they're taken to be: {saved:?}");
        let bar = h.get(Role::ScrollBar, "Scroll sideways");
        let p = vec2(bar.rect.min.x + 3.0, bar.rect.center().y);
        h.drag_at(p, p, 1);
        h.step();
        let value = h.get(Role::ScrollBar, "Scroll sideways").numeric.unwrap().value;
        assert_eq!(value, 0.0, "pressed on the thumb, it stays at the start");
        let header = h.get(Role::ColumnHeader, "A").rect;
        assert!(header.min.x.is_finite() && header.max.x.is_finite(), "{header:?}");
        assert!(h.query(Role::Cell, "c00").is_some(), "the cells are drawn");
        // A screen reader asking for a width past any screen gets the widest a column can be
        // (column A's: B, a million points to the right, isn't drawn, so it isn't reached)
        h.request(Role::Splitter, "Resize A", AccessAction::SetNumber(500.0));
        assert_eq!(h.get(Role::Splitter, "Resize A").numeric.unwrap().value, 500.0);
        h.request(Role::Splitter, "Resize A", AccessAction::SetNumber(1.0e30));
        let b = h.get(Role::Splitter, "Resize A").numeric.unwrap();
        assert_eq!(Some(b.value), b.max);
        assert!(b.value <= 1.0e6 && widest.get() <= 1.0e6, "{}", widest.get());
    }

    #[test]
    fn a_least_width_that_isnt_a_width_lets_the_column_be_its_own() {
        let h = Harness::new_state(|ui, s: &mut Files| {
            let cols = [Column::new("a", "A", 100.0).min_width(f32::NAN), Column::new("b", "B", 80.0).min_width(f32::INFINITY)];
            ui.table("t", ListOptions::new("Tab", 5).height(200.0), &cols, &mut s.sort, &mut s.sel, |ui, c| { ui.label(&format!("c{}{}", c.row, c.column)); });
        }, files(5));
        assert_eq!(h.get(Role::Splitter, "Resize A").numeric.unwrap().value, 100.0);
        let b = h.get(Role::Splitter, "Resize B").numeric.unwrap();
        assert!(b.value.is_finite() && b.value <= 1.0e6, "{b:?}");
        assert!(h.query(Role::Cell, "c01").is_some());
    }

    #[test]
    fn a_sideways_wheel_that_isnt_a_number_leaves_the_table_at_its_start() {
        let mut h = Harness::new_state(|ui, s: &mut Files| {
            let cols = [Column::new("a", "A", 300.0), Column::new("b", "B", 300.0)];
            ui.table("t", ListOptions::new("Tab", 5).height(200.0), &cols, &mut s.sort, &mut s.sel, |ui, c| { ui.label(&format!("c{}{}", c.row, c.column)); });
        }, files(5));
        h.set_size(vec2(300.0, 400.0));
        let at = h.get(Role::Cell, "c00").rect.center();
        h.scroll_at(at, vec2(f32::NAN, 0.0));
        h.step();
        assert_eq!(h.get(Role::ScrollBar, "Scroll sideways").numeric.unwrap().value, 0.0);
        assert!(h.get(Role::ColumnHeader, "A").rect.min.x.is_finite());
        h.scroll_at(at, vec2(-50.0, 0.0));
        assert_eq!(h.get(Role::ScrollBar, "Scroll sideways").numeric.unwrap().value, 50.0, "and the wheel scrolls it after");
    }

    /// 10 rows of 2,000 columns 30 points wide in an 800 point window: the cells run (and the
    /// headers drawn) per frame, and the harness.
    type Wide = Harness<'static, (Option<TableSort>, Selection)>;

    fn wide_table() -> (Wide, std::rc::Rc<Cell<usize>>) {
        let drawn = std::rc::Rc::new(Cell::new(0usize));
        let count = drawn.clone();
        let names: Vec<(String, String)> = (0..2000).map(|k| (format!("c{k}"), format!("Col {k}"))).collect();
        let mut h = Harness::new_state(
            move |ui, s: &mut (Option<TableSort>, Selection)| {
                let cols: Vec<Column> = names.iter().map(|(id, title)| Column::new(id, title, 30.0).min_width(5.0)).collect();
                ui.table("wide", ListOptions::new("Wide", 10).height(400.0), &cols, &mut s.0, &mut s.1, |ui, c| {
                    count.set(count.get() + 1);
                    ui.label(&format!("r{}c{}", c.row, c.column));
                });
            },
            (None, Selection::new()),
        );
        h.set_size(vec2(800.0, 600.0));
        h.step();
        (h, drawn)
    }

    /// A table thousands of columns wide draws only the cells and headers of the columns in
    /// view (it ran the cell closure for every column of every row: 20,000 a frame here).
    #[test]
    fn a_wide_table_draws_only_the_columns_in_view() {
        let (mut h, drawn) = wide_table();
        drawn.set(0);
        h.step();
        // (About 26 columns fit 800 points, on 10 rows)
        assert!(drawn.get() > 0 && drawn.get() <= 10 * 30, "cells drawn: {}", drawn.get());
        let headers = h.all(Role::ColumnHeader);
        assert!(!headers.is_empty() && headers.len() <= 30, "headers: {}", headers.len());
        assert_eq!(headers[0].label, "Col 0");
        assert_eq!(headers[0].position, Some((1, 2000)), "each still says where it is among them all");
        assert!(h.query(Role::Cell, "r0c0").is_some() && h.query(Role::Cell, "r0c1999").is_none());
        // Scrolled to the far end, the last columns are drawn, and the first aren't
        let at = h.get(Role::Cell, "r0c0").rect.center();
        h.scroll_at(at, vec2(-1.0e6, 0.0));
        drawn.set(0);
        h.step();
        assert!(drawn.get() > 0 && drawn.get() <= 10 * 30, "cells drawn: {}", drawn.get());
        assert!(h.query(Role::Cell, "r0c1999").is_some_and(|c| !c.offscreen), "the last column in view");
        assert!(h.query(Role::ColumnHeader, "Col 1999").is_some());
        assert!(h.query(Role::Cell, "r0c0").is_none() && h.query(Role::ColumnHeader, "Col 0").is_none());
        let headers = h.all(Role::ColumnHeader);
        assert!(headers.len() <= 30, "headers: {}", headers.len());
    }

    /// A column whose edge is being dragged is still resized when the pointer takes its edge
    /// out of view, and a focused header out of view keeps its focus.
    #[test]
    fn a_column_held_or_focused_out_of_view_is_still_drawn() {
        let (mut h, _) = wide_table();
        h.focus(Role::ColumnHeader, "Col 1");
        let at = h.get(Role::Cell, "r0c0").rect.center();
        h.scroll_at(at, vec2(-1.0e6, 0.0));
        h.step();
        assert!(h.focused().is_some_and(|n| n.label == "Col 1"), "focus stays on it");
        // Scrolled to where column 5's edge is at the left of the view, and the edge dragged left
        // out of it (the column narrowed out of view), then back: it follows the pointer
        h.scroll_at(at, vec2(1.0e6, 0.0));
        h.scroll_at(at, vec2(-165.0, 0.0));
        let edge = h.get(Role::Splitter, "Resize Col 5").rect.center();
        h.drag_hold(edge, edge - vec2(120.0, 0.0));
        h.release_at(edge + vec2(100.0, 0.0));
        let width = h.get(Role::Splitter, "Resize Col 5").numeric.unwrap().value;
        assert!(width > 100.0, "{width}");
    }

    /// Tab and Shift+Tab go on through a wide table's headers and column edges past its view,
    /// each scrolled into view as it's reached; a screen reader can ask to see one out of view;
    /// a focused column edge resizes its column with Left and Right (2026-12-03: columns
    /// scrolled aside couldn't be reached, nor resized, from the keyboard).
    #[test]
    fn headers_and_edges_out_of_view_are_reached_by_tab_and_a_screen_reader() {
        use crate::input::Key;
        let (mut h, _) = wide_table();
        let view = h.get(Role::Table, "Wide").rect;
        let in_view = |r: crate::geom::Rect| r.min.x >= view.min.x - 0.5 && r.max.x <= view.max.x + 0.5;
        h.focus(Role::ColumnHeader, "Col 0");
        // (A header and its edge a column)
        for _ in 0..60 {
            h.press(Key::Tab);
        }
        h.step();
        let f = h.focused().expect("focus");
        assert_eq!(f.label, "Col 30", "Tab goes on past the view");
        assert!(!f.offscreen && in_view(f.rect), "scrolled into view: {:?}", f.rect);
        h.shortcut(crate::input::Modifiers::SHIFT, Key::Tab);
        h.step();
        let f = h.focused().expect("focus");
        assert_eq!(f.label, "Resize Col 29");
        assert!(in_view(f.rect));
        for _ in 0..59 {
            h.shortcut(crate::input::Modifiers::SHIFT, Key::Tab);
        }
        h.step();
        let f = h.focused().expect("focus");
        assert_eq!(f.label, "Col 0", "and back to the first");
        assert!(in_view(f.rect));
        // A screen reader asks to see a header out of view: the one beside the focused one
        let at = h.get(Role::Cell, "r0c0").rect.center();
        h.scroll_at(at, vec2(-1.0e6, 0.0));
        h.step();
        assert!(h.get(Role::ColumnHeader, "Col 1").offscreen);
        h.request(Role::ColumnHeader, "Col 1", AccessAction::ScrollIntoView);
        h.steps(2);
        let c1 = h.get(Role::ColumnHeader, "Col 1");
        assert!(!c1.offscreen && in_view(c1.rect), "{:?}", c1.rect);
        // A column's edge, focused, resizes it with Left and Right
        h.focus(Role::Splitter, "Resize Col 2");
        h.press(Key::Right);
        assert_eq!(h.get(Role::Splitter, "Resize Col 2").numeric.unwrap().value, 40.0);
        h.press(Key::Left).press(Key::Left);
        assert_eq!(h.get(Role::Splitter, "Resize Col 2").numeric.unwrap().value, 20.0);
    }

    /// A table filling a scroll area is as tall as the area shows (the area's content goes on a
    /// million points down): it draws the rows in sight, and its own scrolling reaches its last.
    #[test]
    fn a_table_filling_a_scroll_area_is_as_tall_as_it_shows() {
        let drawn = std::rc::Rc::new(Cell::new(0usize));
        let count = drawn.clone();
        let mut h = Harness::new_state(
            move |ui, s: &mut Files| {
                ui.scroll_area("page", 400.0, |ui| {
                    let cols = [Column::new("name", "Name", 200.0)];
                    ui.table("t", ListOptions::new("Tab", s.names.len()), &cols, &mut s.sort, &mut s.sel, |ui, c| {
                        count.set(count.get() + 1);
                        ui.label(&s.names[c.row]);
                    });
                });
            },
            files(100_000),
        );
        h.step();
        drawn.set(0);
        h.step();
        assert!(drawn.get() > 0 && drawn.get() <= 20, "{}", drawn.get());
        h.click(Role::Row, "file00000");
        h.press(Key::End);
        assert!(h.query(Role::Row, "file99999").is_some_and(|r| !r.offscreen), "End brings the last row into sight");
    }

    /// Wide tables with ids made from data (`.1`, changing) and one scrolled sideways, all
    /// drawn while `.0`.
    fn tables_from_data(ui: &mut Ui, s: &mut (bool, usize)) {
        if !s.0 {
            return;
        }
        let cols = [Column::new("name", "Name", 200.0), Column::new("size", "Size", 200.0), Column::new("kind", "Kind", 200.0)];
        let (mut sort, mut sel) = (None, Selection::new());
        for (name, id) in [("Wide", 0), ("Preview", s.1 + 1)] {
            ui.table(id, ListOptions::new(name, 5).height(100.0), &cols, &mut sort, &mut sel, |ui, c| {
                ui.label(&format!("{name} {} {}", c.column, c.row));
            });
        }
    }

    /// How many of the tables' Name columns are in sight.
    fn names_shown(h: &Harness<(bool, usize)>) -> usize {
        h.all(Role::ColumnHeader).iter().filter(|c| c.label == "Name" && !c.offscreen).count()
    }

    #[test]
    fn tables_not_drawn_for_a_while_keep_only_how_far_they_were_scrolled_sideways() {
        let mut h = Harness::new_state(tables_from_data, (true, 0));
        h.set_size(vec2(300.0, 400.0));
        h.ctx().memory.forget_after = 8;
        let view = h.get(Role::Table, "Wide").rect;
        h.hold(Modifiers::SHIFT).scroll_at(view.center(), vec2(0.0, -1000.0)).hold(Modifiers::NONE);
        assert_eq!(names_shown(&h), 1, "the first is scrolled past its Name column");
        for n in 1..30 {
            h.state_mut().1 = n;
            h.step();
        }
        h.state_mut().0 = false;
        h.steps(40);
        let kept = h.ctx().memory.data.values().filter(|v| v.downcast_ref::<SideScroll>().is_some()).count();
        assert_eq!(kept, 1, "only the table scrolled sideways is kept");
        h.state_mut().0 = true;
        h.step();
        assert_eq!(names_shown(&h), 1, "it's still scrolled sideways");
    }

    /// A measured table of `rows` rows and 2,000 columns 30 points wide in an 800 point window,
    /// 150 high: row 0's cell in column 1,500 is twelve lines tall. The cells run per frame, and
    /// the harness.
    fn measured_wide(rows: usize) -> (Wide, std::rc::Rc<Cell<usize>>) {
        let drawn = std::rc::Rc::new(Cell::new(0usize));
        let count = drawn.clone();
        let names: Vec<(String, String)> = (0..2000).map(|k| (format!("c{k}"), format!("Col {k}"))).collect();
        let mut h = Harness::new_state(
            move |ui, s: &mut (Option<TableSort>, Selection)| {
                let cols: Vec<Column> = names.iter().map(|(id, title)| Column::new(id, title, 30.0).min_width(5.0)).collect();
                ui.table("wide", ListOptions::new("Wide", rows).height(150.0).measured(), &cols, &mut s.0, &mut s.1, |ui, c| {
                    count.set(count.get() + 1);
                    let lines = if c.row == 0 && c.column == 1500 { 12 } else { 1 };
                    for l in 0..lines {
                        ui.label(&format!("r{}c{} {l}", c.row, c.column));
                    }
                });
            },
            (None, Selection::new()),
        );
        h.set_size(vec2(800.0, 600.0));
        h.step();
        (h, drawn)
    }

    /// Whether row 1 (the second) can't be seen.
    fn second_row_hidden(h: &Wide) -> bool {
        h.all(Role::Row).into_iter().find(|r| r.position.is_some_and(|p| p.0 == 2)).is_none_or(|r| r.offscreen)
    }

    /// A measured table thousands of columns wide lays out the cells in view and only a few out
    /// of sight a frame (it laid out every cell of every row in view: 2,000 a row).
    #[test]
    fn a_measured_wide_table_lays_out_few_cells_out_of_sight_a_frame() {
        let (mut h, drawn) = measured_wide(20);
        for _ in 0..5 {
            drawn.set(0);
            h.step();
            // (About 26 columns fit 800 points, on at most 20 rows)
            assert!(drawn.get() > 0 && drawn.get() <= 20 * 30 + MEASURE_BUDGET, "cells laid out: {}", drawn.get());
        }
        assert!(h.output().needs_repaint, "frames are asked for while rows aren't measured");
        assert!(h.query(Role::Cell, "r0c0 0").is_some() && h.query(Role::Cell, "r0c1999 0").is_none(), "cells out of sight aren't shown to a screen reader");
        let labels = h.all(Role::Label);
        assert!(!labels.is_empty() && labels.iter().all(|l| l.parent.and_then(|p| h.tree().get(p)).is_some_and(|p| p.role == Role::Cell)), "nor is what's in them");
    }

    /// A measured row's height settles, within the frames it takes to lay out every cell, to
    /// its tallest cell out of sight sideways, and stays there however far it's scrolled.
    #[test]
    fn measured_rows_settle_to_their_tallest_cell_out_of_sight() {
        let (mut h, drawn) = measured_wide(10);
        assert!(!second_row_hidden(&h), "row 0's tall cell isn't measured yet");
        // (2,000 columns of at most 10 rows in view, `MEASURE_BUDGET` a frame)
        let most = 10 * 2000 / MEASURE_BUDGET + 2;
        let mut frames = 0;
        while h.output().needs_repaint {
            assert!(frames < most, "settled within {most} frames");
            h.step();
            frames += 1;
        }
        assert!(second_row_hidden(&h), "row 0 fills the view");
        // At rest, no frames asked for and few cells laid out
        drawn.set(0);
        h.step();
        assert!(!h.output().needs_repaint);
        assert!(drawn.get() <= 10 * 30 + MEASURE_BUDGET, "{}", drawn.get());
        // Scrolled sideways (to the tall cell, past it, back), row 0 keeps its height
        let at = h.get(Role::Cell, "r0c0 0").rect.center();
        for dx in [-1500.0 * 30.0 + 400.0, -1.0e6, 1.0e6] {
            h.scroll_at(at, vec2(dx, 0.0));
            h.steps(2);
            assert!(second_row_hidden(&h), "scrolled {dx}");
        }
    }

    /// Every row in view of a measured table gets through its columns out of sight, the rows
    /// at the bottom too, within the frames that takes, and then no more frames are asked for
    /// (the top rows sweeping again took the whole budget each frame, so the rows below never
    /// got theirs and frames were asked for forever).
    #[test]
    fn every_row_in_view_is_measured_and_then_frames_stop() {
        // 72 columns 100 wide in an 800 point window: 8 in view, 64 out of sight. Each row's
        // last cell is three lines tall.
        let mut h = Harness::new_state(
            |ui, s: &mut (Option<TableSort>, Selection)| {
                let names: Vec<String> = (0..72).map(|k| format!("c{k}")).collect();
                let cols: Vec<Column> = names.iter().map(|n| Column::new(n, n, 100.0)).collect();
                ui.table("t", ListOptions::new("Rows", 60).height(1000.0).measured(), &cols, &mut s.0, &mut s.1, |ui, c| {
                    let lines = if c.column == 71 { 3 } else { 1 };
                    for l in 0..lines {
                        ui.label(&format!("r{}c{} {l}", c.row, c.column));
                    }
                });
            },
            (None, Selection::new()),
        );
        h.set_size(vec2(800.0, 1100.0));
        h.step();
        let shown = |h: &Harness<(Option<TableSort>, Selection)>| h.all(Role::Row).into_iter().filter(|r| r.position.is_some() && !r.offscreen).collect::<Vec<_>>();
        let rows = shown(&h).len();
        assert!(rows >= 20, "rows in view: {rows}");
        // (The first rows get through their columns the first frame; the last can't yet)
        let one_line = shown(&h).last().unwrap().rect.height();
        // (Each row in view has 64 cells out of sight, `MEASURE_BUDGET` a frame)
        let most = rows * 64 / MEASURE_BUDGET + 2;
        let mut frames = 0;
        while h.output().needs_repaint {
            assert!(frames < most, "settled within {most} frames");
            h.step();
            frames += 1;
        }
        let rows = shown(&h);
        assert!(rows.len() > 1);
        for r in &rows {
            assert!(r.rect.height() > one_line * 1.5, "row {:?} is as tall as its last cell: {}", r.position, r.rect.height());
        }
        h.step();
        assert!(!h.output().needs_repaint, "no frames asked for at rest");
    }

    /// Once every row has been through its columns, each row drawn sweeps them again in turn,
    /// those below the first too: a row with more columns out of sight than the frame's budget
    /// took it all each frame, so a cell that grew in a lower row was never found.
    #[test]
    fn every_row_sweeps_again_in_turn_when_rows_have_more_columns_out_of_sight_than_the_budget() {
        // 300 columns 100 wide in an 800 point window: 8 in view, 292 out of sight, in each
        // of 10 rows. `.2` is the row whose last cell is six lines tall.
        let mut h = Harness::new_state(
            |ui, s: &mut (Option<TableSort>, Selection, usize)| {
                let names: Vec<String> = (0..300).map(|k| format!("c{k}")).collect();
                let cols: Vec<Column> = names.iter().map(|n| Column::new(n, n, 100.0)).collect();
                let tall = s.2;
                ui.table("t", ListOptions::new("Rows", 10).height(1000.0).measured(), &cols, &mut s.0, &mut s.1, |ui, c| {
                    let lines = if c.column == 299 && c.row == tall { 6 } else { 1 };
                    for l in 0..lines {
                        ui.label(&format!("r{}c{} {l}", c.row, c.column));
                    }
                });
            },
            (None, Selection::new(), usize::MAX),
        );
        h.set_size(vec2(800.0, 1100.0));
        h.step();
        let mut frames = 0;
        while h.output().needs_repaint {
            assert!(frames < 100, "settles");
            h.step();
            frames += 1;
        }
        let height = |h: &Harness<(Option<TableSort>, Selection, usize)>, row: u32| h.all(Role::Row).into_iter().find(|r| r.position.is_some_and(|p| p.0 == row)).unwrap().rect.height();
        let one_line = height(&h, 7);
        // Row 6's last cell grows (with nothing saying the rows changed): found within a
        // sweep of every row
        h.state_mut().2 = 6;
        let most = 10 * 292 / MEASURE_BUDGET + 4;
        let mut frames = 0;
        while height(&h, 7) < one_line * 3.0 {
            assert!(frames < most, "row 6 found six lines tall within {most} frames: {}", height(&h, 7));
            h.step();
            frames += 1;
        }
    }

    /// Out-of-sight heights a measured table keeps go with it once it isn't drawn for a while,
    /// and a long scroll keeps only so many rows' worth.
    #[test]
    fn a_measured_tables_out_of_sight_heights_are_not_kept_for_good() {
        let mut h = Harness::new_state(
            |ui, s: &mut (Files, bool)| {
                if !s.1 {
                    return;
                }
                let cols = [Column::new("name", "Name", 200.0), Column::new("size", "Size", 200.0), Column::new("kind", "Kind", 200.0)];
                ui.table("t", ListOptions::new("Long", s.0.names.len()).height(200.0).measured(), &cols, &mut s.0.sort, &mut s.0.sel, |ui, c| {
                    ui.label(&format!("{} {}", c.column, c.row));
                });
            },
            (files(5000), true),
        );
        h.set_size(vec2(300.0, 400.0));
        h.ctx().memory.forget_after = 8;
        let rows_kept = |h: &mut Harness<(Files, bool)>| h.ctx().memory.data.values().filter_map(|v| v.downcast_ref::<MeasuredCells>()).map(|m| m.rows.len()).collect::<Vec<_>>();
        let view = h.get(Role::Table, "Long").rect;
        for _ in 0..200 {
            h.scroll_at(view.center(), vec2(0.0, -200.0));
        }
        let kept = rows_kept(&mut h);
        assert_eq!(kept.len(), 1);
        assert!(kept[0] <= MEASURE_ROWS_KEPT + 20, "rows kept: {}", kept[0]);
        h.state_mut().1 = false;
        h.steps(40);
        assert!(rows_kept(&mut h).is_empty(), "gone once it isn't drawn");
    }

    /// Rows of a measured table, by name: "a" has a cell out of sight sideways (column 5) six
    /// lines tall, "d" that and two lines in view (column 0), the rest one line.
    struct Named {
        names: Vec<&'static str>,
        version: u64,
        sort: Option<TableSort>,
        sel: Selection,
    }

    type NamedHarness = Harness<'static, Named>;

    /// The columns out of sight beside a named table's Name column: a row's sweep takes more
    /// frames than a click and a pointer moving away give.
    const NAMED_COLUMNS: usize = 400;

    /// The most frames a named table with 20 rows in view takes to measure them all.
    const NAMED_SETTLE: usize = 20 * (NAMED_COLUMNS + 1) / MEASURE_BUDGET + 4;

    /// A measured table 400 points wide of a sortable Name column and `NAMED_COLUMNS`
    /// unsortable columns 100 wide (each row's sweep takes frames), 400 high; the app sorts its
    /// rows by name when told.
    fn named_table(names: Vec<&'static str>) -> NamedHarness {
        let ids: Vec<String> = (0..NAMED_COLUMNS).map(|i| format!("c{i}")).collect();
        let mut h = Harness::new_state(
            move |ui, s: &mut Named| {
                let mut cols = vec![Column::new("name", "Name", 100.0)];
                cols.extend(ids.iter().map(|id| Column::new(id, id, 100.0).unsortable()));
                let names = s.names.clone();
                let opts = ListOptions::new("Named", names.len()).height(400.0).measured().version(s.version);
                let r = ui.table("t", opts, &cols, &mut s.sort, &mut s.sel, |ui, c| {
                    let n = names[c.row];
                    let lines = match (c.column, n) {
                        (0, "d") => 2,
                        (5, "a" | "d") => 6,
                        _ => 1,
                    };
                    for l in 0..lines {
                        ui.label(&format!("{n} {} {l}", c.column));
                    }
                });
                if r.sort_changed {
                    s.names.sort();
                    if s.sort.as_ref().is_some_and(|s| s.direction == SortDirection::Descending) {
                        s.names.reverse();
                    }
                }
            },
            Named { names, version: 0, sort: None, sel: Selection::new() },
        );
        h.set_size(vec2(400.0, 600.0));
        h
    }

    /// Steps while frames are asked for, failing past `NAMED_SETTLE`, and returns how many it
    /// took.
    fn settle(h: &mut NamedHarness, what: &str) -> usize {
        let most = NAMED_SETTLE;
        let mut frames = 0;
        while h.output().needs_repaint {
            assert!(frames < most, "{what}: settled within {most} frames");
            h.step();
            frames += 1;
        }
        frames
    }

    /// Each row drawn's place and height.
    fn row_heights(h: &NamedHarness) -> Vec<(usize, f32)> {
        h.all(Role::Row).into_iter().filter_map(|r| r.position.map(|p| (p.0 as usize - 1, r.rect.height()))).collect()
    }

    /// A measured table's rows, after any kind of change, come to be as tall as their tallest
    /// cells within the frames that takes, frames asked for until then and none after. (A row
    /// kept the height measured for the row before it in its place: sorted, as the app sorts
    /// after `table` returns, the frame the header was clicked measured the rows before into
    /// the rows after; filtered or replaced, nothing measured again; and no frames were asked
    /// for, so the wrong height stayed.)
    #[test]
    fn measured_rows_come_to_their_tallest_cell_after_any_change() {
        type Change = fn(&mut NamedHarness);
        let away = |h: &mut NamedHarness| {
            h.hover_at(vec2(-50.0, -50.0));
        };
        let click_name: Change = |h| {
            h.click(Role::ColumnHeader, "Name");
        };
        let cases: Vec<(&str, Vec<&'static str>, Option<Change>, Change)> = vec![
            ("scrolled", { let mut v = vec!["b"; 40]; v[30] = "a"; v[34] = "d"; v }, None, |h| {
                let view = h.get(Role::Table, "Named").rect;
                h.scroll_at(view.center(), vec2(0.0, -600.0));
            }),
            ("sorted", vec!["b", "c", "a"], None, click_name),
            ("sorted the other way", vec!["d", "b", "c"], Some(click_name), click_name),
            ("sorted, the tall row going out of view", { let mut v = vec!["b"; 40]; v[0] = "a"; v }, Some(click_name), click_name),
            ("filtered", vec!["a", "b"], None, |h| h.state_mut().names = vec!["b"]),
            ("filtered to a taller row", vec!["b", "a"], None, |h| h.state_mut().names = vec!["a"]),
            ("replaced, said by the version", vec!["a", "b", "c"], None, |h| {
                let s = h.state_mut();
                (s.names, s.version) = (vec!["b", "a", "c"], 1);
            }),
            ("replaced, seen in view", vec!["d", "b", "c"], None, |h| h.state_mut().names = vec!["b", "d", "c"]),
            ("replaced, seen shorter in view", vec!["d", "b", "c"], None, |h| h.state_mut().names = vec!["b", "b", "c"]),
            ("a column resized", vec!["a", "b", "c"], None, |h| {
                h.request(Role::Splitter, "Resize Name", AccessAction::SetNumber(160.0));
            }),
        ];
        for (what, names, before, change) in cases {
            let mut h = named_table(names);
            h.step();
            settle(&mut h, what);
            if let Some(before) = before {
                before(&mut h);
                away(&mut h);
                settle(&mut h, what);
            }
            // (A row of one line, to compare with)
            let short = h.state().names.iter().position(|n| *n == "b").expect("a short row");
            let one = row_heights(&h).into_iter().find(|r| r.0 == short).unwrap().1;
            change(&mut h);
            away(&mut h);
            let frames = settle(&mut h, what);
            let names = h.state().names.clone();
            let rows = row_heights(&h);
            assert!(!rows.is_empty(), "{what}");
            for (i, height) in &rows {
                if matches!(names[*i], "a" | "d") {
                    assert!(*height > one * 4.0, "{what}: row {i} ({}) as tall as its tallest cell, after {frames} frames: {height} ({one} a line)", names[*i]);
                } else {
                    assert!((height - one).abs() < 0.5, "{what}: row {i} ({}) one line, after {frames} frames: {height} ({one} a line)", names[*i]);
                }
            }
            assert!(!h.step().needs_repaint, "{what}: no frames asked for at rest");
            assert_eq!(row_heights(&h), rows, "{what}: and the rows stay as they are");
        }
    }

    /// Rows changed in place only out of sight sideways, without the app saying so, are found
    /// once a row swept again comes out another height, given frames (the pointer moving, say):
    /// from then on frames are asked for until every row is as tall as its tallest cell (they
    /// stopped as the frames did, leaving rows not yet swept again at the heights before).
    #[test]
    fn rows_changed_out_of_sight_are_all_measured_once_one_is_found() {
        let mut h = named_table(vec!["b"; 8]);
        h.step();
        settle(&mut h, "at first");
        let one = row_heights(&h)[0].1;
        h.state_mut().names[1] = "a";
        let most = NAMED_SETTLE;
        let mut frames = 0;
        while row_heights(&h)[1].1 < one * 4.0 {
            assert!(frames < most, "row 1's tall cell is found within {most} frames");
            h.step();
            frames += 1;
        }
        assert!(h.output().needs_repaint, "found, frames are asked for");
        // (Measured again, row 1 keeps the height found meanwhile: it doesn't drop back)
        let mut frames = 0;
        while h.output().needs_repaint {
            assert!(frames < most, "settled within {most} frames");
            h.step();
            frames += 1;
            assert!(row_heights(&h)[1].1 > one * 4.0, "row 1 stays tall, frame {frames}");
        }
        let names = h.state().names.clone();
        for (i, height) in row_heights(&h) {
            assert_eq!(height > one * 4.0, names[i] == "a", "row {i}: {height} ({one} a line)");
        }
        assert!(!h.step().needs_repaint, "none after");
    }

    /// A measured table of rows five lines tall: Page Down goes by their heights, never past
    /// rows that weren't seen (it went by the guessed row height, a dozen rows where three fit).
    #[test]
    fn page_down_in_a_measured_table_passes_only_rows_seen() {
        let mut h = Harness::new_state(
            |ui, s: &mut (Option<TableSort>, Selection)| {
                let cols = [Column::new("log", "Log", 300.0)];
                ui.table("t", ListOptions::new("Log", 1000).height(300.0).measured(), &cols, &mut s.0, &mut s.1, |ui, c| {
                    ui.label(&format!("Row {}", c.row));
                    for _ in 0..4 {
                        ui.label("more");
                    }
                });
            },
            (None, Selection::new()),
        );
        h.steps(3);
        let in_sight = |h: &Harness<(Option<TableSort>, Selection)>| -> Vec<usize> {
            h.all(Role::Row).into_iter().filter(|r| !r.offscreen).filter_map(|r| r.position).map(|p| p.0 as usize - 1).collect()
        };
        h.click(Role::Row, "Row 0 more more more more");
        for _ in 0..5 {
            let (c, before) = (h.state().1.cursor().unwrap(), in_sight(&h));
            h.press(Key::PageDown);
            h.steps(2);
            let (to, after) = (h.state().1.cursor().unwrap(), in_sight(&h));
            assert!(to > c && after.contains(&to), "from {c} to {to}, seeing {after:?}");
            assert!((c..=to).all(|r| before.contains(&r) || after.contains(&r)), "from {c} to {to}: seen {before:?} then {after:?}");
        }
    }

    // (2026-12-03: each row took an id from the table's UI, so the widgets after a table got
    // other ids whenever the rows drawn changed)
    #[test]
    fn widgets_after_a_table_keep_their_ids_however_many_rows_are_drawn() {
        let drawn = Cell::new(0usize);
        let mut h = Harness::new_state(
            |ui, s: &mut Files| {
                app(s, ui, &drawn);
                ui.button("After");
            },
            files(100),
        );
        let after = h.get(Role::Button, "After").id;
        let rows = |h: &Harness<Files>| h.all(Role::Row).len();
        let before = rows(&h);
        let table = h.get(Role::Table, "Changed files").rect.center();
        let mut seen = vec![before];
        for _ in 0..4 {
            h.scroll_at(table, vec2(0.0, -7.0));
            seen.push(rows(&h));
            assert_eq!(h.get(Role::Button, "After").id, after, "the same id at another offset");
        }
        assert!(seen.iter().any(|&n| n != before), "another number of rows drawn: {seen:?}");
    }
}
