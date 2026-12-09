//! Virtual lists: tens of thousands of rows (changed files, processes, log lines) in a scroll
//! area of their own, only the rows in view drawn, chosen with the mouse and the keyboard.

use crate::access::{AccessAction, Role};
use crate::context::Id;
use crate::geom::{Color, Rect, vec2};
use crate::input::{InputEvent, Key};
use crate::ui::{Direction, Response, Sense, Ui};
use std::collections::BTreeMap;
use std::hash::Hash;
use std::ops::Range;

/// Rows kept as runs: each run's first row and its last (both included), the runs apart and
/// not touching, and how many rows they hold. Every one of millions of rows chosen is one run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Runs {
    runs: BTreeMap<usize, usize>,
    len: usize,
}

impl Runs {
    /// The run holding row `i`.
    fn run_of(&self, i: usize) -> Option<(usize, usize)> {
        self.runs.range(..=i).next_back().filter(|&(_, &last)| i <= last).map(|(&first, &last)| (first, last))
    }

    fn contains(&self, i: usize) -> bool {
        self.run_of(i).is_some()
    }

    fn clear(&mut self) {
        self.runs.clear();
        self.len = 0;
    }

    /// Only rows `first..=last`.
    fn set_only(&mut self, first: usize, last: usize) {
        self.runs.clear();
        self.runs.insert(first, last);
        self.len = (last - first).saturating_add(1);
    }

    /// Row `i` added (joining the runs either side): false when it was there.
    fn insert(&mut self, i: usize) -> bool {
        if self.contains(i) {
            return false;
        }
        let (mut first, mut last) = (i, i);
        if let Some((&f, &l)) = self.runs.range(..i).next_back()
            && l + 1 == i {
                first = f;
            }
        if let Some(next) = i.checked_add(1)
            && let Some(l) = self.runs.remove(&next) {
                last = l;
            }
        self.runs.insert(first, last);
        self.len = self.len.saturating_add(1);
        true
    }

    /// Row `i` taken out (splitting its run): false when it wasn't there.
    fn remove(&mut self, i: usize) -> bool {
        let Some((first, last)) = self.run_of(i) else { return false };
        self.runs.remove(&first);
        if first < i {
            self.runs.insert(first, i - 1);
        }
        if i < last {
            self.runs.insert(i + 1, last);
        }
        self.len = self.len.saturating_sub(1);
        true
    }

    /// Rows at or past `total` forgotten: only the runs past it are looked at.
    fn truncate(&mut self, total: usize) {
        if self.runs.last_key_value().is_none_or(|(_, &last)| last < total) {
            return;
        }
        let gone = self.runs.split_off(&total);
        let mut dropped = gone.iter().fold(0usize, |n, (&f, &l)| n.saturating_add((l - f).saturating_add(1)));
        if let Some((_, last)) = self.runs.last_key_value().map(|(&f, &l)| (f, l)).filter(|&(_, l)| l >= total) {
            dropped = dropped.saturating_add(last - total + 1);
            if let Some(l) = self.runs.values_mut().next_back() {
                *l = total - 1;
            }
        }
        self.len = self.len.saturating_sub(dropped);
    }

    fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        self.runs.iter().flat_map(|(&first, &last)| first..=last)
    }

    fn first(&self) -> Option<usize> {
        self.runs.keys().next().copied()
    }
}

/// Which rows of a list or table are chosen, and the row the keyboard is on. The app keeps it
/// (it's the app's data as much as the rows are), and reads or changes it between frames.
/// Rows chosen together are kept as one run, so choosing all of millions costs no more than one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    rows: Runs,
    /// The row the keyboard is on (the last one clicked or moved to).
    cursor: Option<usize>,
    /// Where a Shift+click or Shift+arrow range starts.
    anchor: Option<usize>,
}

impl Selection {
    /// Nothing chosen.
    pub fn new() -> Selection {
        Selection::default()
    }

    /// Whether row `i` is chosen.
    pub fn is_selected(&self, i: usize) -> bool {
        self.rows.contains(i)
    }

    /// The chosen rows, in order.
    pub fn selected(&self) -> impl Iterator<Item = usize> + '_ {
        self.rows.iter()
    }

    /// The first chosen row (the only one, in a list that chooses one).
    pub fn first(&self) -> Option<usize> {
        self.rows.first()
    }

    /// How many rows are chosen.
    pub fn len(&self) -> usize {
        self.rows.len
    }

    /// Whether no row is chosen.
    pub fn is_empty(&self) -> bool {
        self.rows.len == 0
    }

    /// The row the keyboard is on.
    pub fn cursor(&self) -> Option<usize> {
        self.cursor
    }

    /// Only row `i` chosen, the keyboard on it.
    pub fn select_only(&mut self, i: usize) {
        self.rows.set_only(i, i);
        self.cursor = Some(i);
        self.anchor = Some(i);
    }

    /// Row `i` chosen or not, the others left as they are (Ctrl+click).
    pub fn toggle(&mut self, i: usize) {
        if !self.rows.remove(i) {
            self.rows.insert(i);
        }
        self.cursor = Some(i);
        self.anchor = Some(i);
    }

    /// The rows from the anchor (the last row clicked alone) to `i` chosen, and no others
    /// (Shift+click, Shift+arrows).
    pub fn select_range_to(&mut self, i: usize) {
        let a = self.anchor.unwrap_or(i);
        self.rows.set_only(a.min(i), a.max(i));
        self.cursor = Some(i);
        self.anchor = Some(a);
    }

    /// Every one of `total` rows chosen.
    pub fn select_all(&mut self, total: usize) {
        match total.checked_sub(1) {
            Some(last) => self.rows.set_only(0, last),
            None => self.rows.clear(),
        }
    }

    /// Nothing chosen (the keyboard stays where it is).
    pub fn clear(&mut self) {
        self.rows.clear();
    }

    /// Moves the keyboard to row `i` without changing what's chosen (Ctrl+arrows).
    pub fn set_cursor(&mut self, i: Option<usize>) {
        self.cursor = i;
    }

    /// How many runs of rows are kept (for tests: few, however many rows are chosen).
    #[cfg(test)]
    fn runs(&self) -> usize {
        self.rows.runs.len()
    }

    /// Forgets rows at or past `total` (the list got shorter).
    pub fn truncate(&mut self, total: usize) {
        self.rows.truncate(total);
        if self.cursor.is_some_and(|c| c >= total) {
            self.cursor = total.checked_sub(1);
        }
        if self.anchor.is_some_and(|a| a >= total) {
            self.anchor = self.cursor;
        }
    }
}

/// How a virtual list is drawn: its rows, their height, and how they're chosen.
#[derive(Clone, Debug)]
pub struct ListOptions<'a> {
    /// What the list is called, for a screen reader.
    pub label: &'a str,
    /// How many rows there are.
    pub rows: usize,
    /// Each row's height; None is the theme's row height. With `measured`, the height a row is
    /// taken to have until it's drawn.
    pub row_height: Option<f32>,
    /// Rows are as tall as what's drawn in them, measured as they're drawn (wrapped text).
    pub measured: bool,
    /// The list's height; `f32::INFINITY` is down to the bottom of the UI it's in.
    pub height: f32,
    /// Rows can be chosen (a list box). Without, it's a plain list (log lines): the keys scroll it.
    pub selectable: bool,
    /// More than one row can be chosen: Ctrl+click, Shift+click, Shift+arrows and Ctrl+A.
    pub multi_select: bool,
    /// Changes whenever what's in the rows does (the app's own count of its changes to them).
    /// A measured table measures its rows again when it does, cells out of sight sideways too;
    /// lists measure every row they draw each frame, so they don't need it.
    pub version: u64,
    /// A row brought into sight this frame (the app moving through its rows itself, in a list
    /// whose rows can't be chosen).
    pub reveal: Option<usize>,
}

impl<'a> ListOptions<'a> {
    /// `rows` rows, of the theme's row height, filling the height left, one chosen at a time.
    pub fn new(label: &'a str, rows: usize) -> ListOptions<'a> {
        ListOptions { label, rows, row_height: None, measured: false, height: f32::INFINITY, selectable: true, multi_select: false, version: 0, reveal: None }
    }

    /// The list `height` points tall.
    pub fn height(mut self, height: f32) -> Self {
        self.height = height;
        self
    }

    /// Rows `h` points tall.
    pub fn row_height(mut self, h: f32) -> Self {
        self.row_height = Some(h);
        self
    }

    /// Rows as tall as what's drawn in them (`row_height` is the guess until they're drawn).
    pub fn measured(mut self) -> Self {
        self.measured = true;
        self
    }

    /// What's in the rows changed when `v` does (see `version`).
    pub fn version(mut self, v: u64) -> Self {
        self.version = v;
        self
    }

    /// Several rows can be chosen at once.
    pub fn multi_select(mut self) -> Self {
        self.multi_select = true;
        self.selectable = true;
        self
    }

    /// Row `i` brought into sight this frame.
    pub fn reveal(mut self, i: usize) -> Self {
        self.reveal = Some(i);
        self
    }

    /// Rows can't be chosen (a log): the keys scroll the list.
    pub fn not_selectable(mut self) -> Self {
        self.selectable = false;
        self.multi_select = false;
        self
    }
}

/// The row being drawn, as the row closure gets it.
#[derive(Copy, Clone, Debug)]
pub struct ListRow {
    /// Which row (from 0).
    pub index: usize,
    pub selected: bool,
    /// The keyboard is on it, and the list has focus.
    pub current: bool,
    /// Where it is. A measured row's height is the guess; it's as tall as what's drawn.
    pub rect: Rect,
}

/// What happened to a virtual list this frame.
#[derive(Clone, Debug, Default)]
pub struct ListResponse {
    /// The list as one widget: it has focus while the keyboard moves among its rows.
    pub response: Response,
    /// The selection changed (by a click, a key or a screen reader).
    pub selection_changed: bool,
    /// A row was double-clicked, or Enter pressed on it.
    pub activated: Option<usize>,
    /// A row was clicked.
    pub clicked: Option<usize>,
    /// A row was right-clicked (or the menu key, or Shift+F10, pressed on it): its context
    /// menu. The row is chosen first, unless it already is.
    pub context_menu: Option<usize>,
    /// The rows drawn this frame.
    pub visible: Range<usize>,
}

/// The tallest a row can be (one taller is taken to be this tall).
const MAX_ROW_HEIGHT: f32 = 1e5;

/// A height for a row: `h` when it's a height, `or` when it isn't one at all, at least a point
/// and at most `MAX_ROW_HEIGHT`.
fn row_height(h: f32, or: f32) -> f32 {
    [h, or].into_iter().find(|v| v.is_finite()).unwrap_or(1.0).clamp(1.0, MAX_ROW_HEIGHT)
}

/// Content no more than this past its view fits it: a scroll range that short is float rounding (content measured at a
/// place that moves by a hair from frame to frame, a dialog centred by its own size), never something to scroll to, and
/// showing a scrollbar for it shows and hides one frame after frame (2026-12-09, the Add Trigger dialog).
pub(crate) const FITS_WITHIN: f64 = 0.5;

/// How far content `content` long scrolls in a view `view` long: 0 when it fits, within `FITS_WITHIN`.
pub(crate) fn scroll_range(content: f64, view: f64) -> f64 {
    let over = content - view;
    if over > FITS_WITHIN { over } else { 0.0 }
}

/// `offset` kept to `0..=max` (`max` is never below 0), and back to the top when it isn't a
/// number.
pub(crate) fn clamp_offset<T: Into<f64> + Copy>(offset: f64, max: T) -> f64 {
    let max = max.into().max(0.0);
    if offset.is_finite() { offset.max(0.0).min(max) } else { 0.0 }
}

/// What a list keeps between frames: where it's scrolled to, and its rows' measured heights.
/// (Offsets are in f64, so a row's top is exact however far down a long list it is.)
#[derive(Default, Clone)]
pub(crate) struct ListMemory {
    offset: f64,
    drag_start_offset: f64,
    /// Measured lists: every row's height (the guess until drawn), and where each starts.
    heights: RowHeights,
    /// The row the keys went to (and where in sight it goes), kept in sight while the rows
    /// round it are measured (their heights were guesses when it was scrolled to) and while the
    /// scroll area round the list is asked to bring it there.
    follow: Option<(usize, Keep)>,
    /// How far the scroll area round it was asked to scroll last frame to bring that row into
    /// sight (none when it wasn't asked): asked the same again, it didn't move, and isn't asked
    /// again.
    asked: Option<f32>,
    /// While a row is followed: where the list's top was on screen last frame, and how far the
    /// scroll area round it was asked to scroll then (0 when it wasn't). Moved otherwise (by
    /// the area's scrollbar, or the wheel over what's round the list), the row isn't followed.
    followed_from: Option<(f32, f32)>,
    /// A page the keys went (down, and from which row) waiting for the scroll area round the
    /// list to bring the row it goes from to the edge of the sight it starts from.
    paging: Option<(bool, usize)>,
    /// Measured lists not drawn for a while (their heights forgotten): the row that was at the
    /// top and how far into it, so the list comes back to it once drawn again.
    anchor: Option<(usize, f64)>,
}

impl ListMemory {
    /// Scrolled to its top and kept at no row, as it starts (heights measured are only what
    /// drawing it measures again).
    pub(crate) fn at_rest(&self) -> bool {
        // (Nor while it keeps the row it was at: 2026-12-03, dropped, it lost its place)
        self.offset == 0.0 && self.follow.is_none() && self.paging.is_none() && self.anchor.is_none()
    }

    /// Not drawn for a while: its measured heights go (a list per file previewed would keep
    /// every one), and where it was scrolled to is kept as the row at its top.
    pub(crate) fn trim(&mut self) {
        let n = self.heights.heights.len();
        // (A list at its top keeps nothing: it comes back there anyway)
        if n > 0 && self.offset > 0.0 {
            let row = self.heights.rows_above(self.offset + 0.5);
            self.anchor = Some((row, (self.offset - self.heights.top(row)).max(0.0)));
        }
        self.heights = RowHeights::default();
        self.follow = None;
        self.asked = None;
        self.paging = None;
        self.drag_start_offset = 0.0;
    }
}

/// Where in sight a row the keys went to is kept.
#[derive(Copy, Clone, Debug, PartialEq)]
enum Keep {
    /// Just in sight, scrolled no further than that (the keyboard row of a list that chooses).
    Near,
    /// At the top of the sight (a plain list's row, and the row a page down goes from).
    Top,
    /// At the bottom (the end of a plain list, and the row a page up goes from).
    Bottom,
}

/// How far the scroll area round a list scrolls (down, in points) to keep `row` (where it is
/// on the screen) in sight as `keep` says, the sight being what the area's `clip` shows of the
/// list's `view`. It scrolls only for a row the list can't keep there itself, and takes a row
/// to the top or bottom of the area (more of the list comes into sight as it scrolls), but not
/// a list's end past the area's edge.
fn outer_scroll(row: Rect, keep: Keep, view: Rect, clip: Rect) -> f32 {
    let (top, bottom) = (clip.min.y.max(view.min.y), clip.max.y.min(view.max.y));
    if bottom <= top {
        return 0.0;
    }
    // (To the area's top or bottom; a row taller than the area to its top)
    let up = (row.min.y - clip.min.y).min(0.0);
    let down = if row.height() > clip.height() { row.min.y - clip.min.y } else { row.max.y - clip.max.y }.max(0.0);
    match keep {
        _ if row.min.y < top - 0.5 => up,
        Keep::Near if row.max.y > bottom + 0.5 => down,
        Keep::Top if row.min.y > top + 0.5 => (row.min.y - clip.min.y).min(view.max.y - clip.max.y).max(0.0),
        Keep::Bottom if row.max.y > bottom + 0.5 => down,
        Keep::Bottom if row.max.y < bottom - 0.5 => (row.max.y - clip.max.y).max(view.min.y - clip.min.y).min(0.0),
        _ => 0.0,
    }
}

/// Every row's height, summed as a Fenwick tree: where a row starts, the row at a height, and a
/// row's height changed, each in time that grows with the log of the rows, so a list of a
/// million measured rows does only the work of the rows it draws.
#[derive(Default, Clone)]
struct RowHeights {
    heights: Vec<f32>,
    /// From 1: `sums[i]` is the sum of the `i & -i` heights ending at row `i - 1`. (In f64, so
    /// heights changed again and again don't drift.)
    sums: Vec<f64>,
}

impl RowHeights {
    /// `n` rows: those past it forgotten, new ones `guess` tall.
    fn resize(&mut self, n: usize, guess: f32) {
        if self.sums.is_empty() {
            self.sums.push(0.0);
        }
        if n < self.heights.len() {
            // (A Fenwick tree's first `n` sums are those of its first `n` rows)
            self.heights.truncate(n);
            self.sums.truncate(n + 1);
        }
        while self.heights.len() < n {
            self.heights.push(guess);
            let i = self.heights.len();
            let low = i.isolate_lowest_one();
            let sum = guess as f64 + self.top(i - 1) - self.top(i - low);
            self.sums.push(sum);
        }
    }

    fn get(&self, i: usize) -> f32 {
        self.heights[i]
    }

    /// Row `i` is `h` tall.
    fn set(&mut self, i: usize, h: f32) {
        let delta = h as f64 - self.heights[i] as f64;
        self.heights[i] = h;
        let mut k = i + 1;
        while k < self.sums.len() {
            self.sums[k] += delta;
            k += k.isolate_lowest_one();
        }
    }

    /// Where row `i` starts: the height of the rows before it (`len()` for the whole list).
    fn top(&self, i: usize) -> f64 {
        let (mut k, mut sum) = (i.min(self.heights.len()), 0.0);
        while k > 0 {
            sum += self.sums[k];
            k &= k - 1;
        }
        sum
    }

    /// The most rows whose heights add up to no more than `y` (the row `y` is in, when it's
    /// on the list), as `top` gives them: an offset set to a row's top finds that row.
    fn rows_above(&self, y: f64) -> usize {
        let n = self.heights.len();
        let (mut at, mut left) = (0, y);
        let mut step = if n == 0 { 0 } else { 1 << (usize::BITS - 1 - n.leading_zeros()) };
        while step > 0 {
            if at + step <= n && self.sums[at + step] <= left {
                at += step;
                left -= self.sums[at];
            }
            step >>= 1;
        }
        // (A top summed another way can be a hair either side of the sum: go by `top`)
        while at > 0 && self.top(at) > y {
            at -= 1;
        }
        while at < n && self.top(at + 1) <= y {
            at += 1;
        }
        at
    }
}

/// The roles a list's nodes take: the list's own, and each row's.
#[derive(Copy, Clone)]
pub(crate) struct ListRoles {
    pub list: Role,
    pub row: Role,
}

/// A request to bring a rect into view, for the scroll area it was made in (`scroll_to_rect`).
#[derive(Default, Clone, Copy)]
pub(crate) struct ScrollRequest {
    /// Counts requests, so a scroll area knows one was made while its content was drawn.
    pub seq: u64,
    pub frame: u64,
    pub rect: Option<Rect>,
}

/// Where the pending `ScrollRequest` is kept.
pub(crate) const SCROLL_REQUEST: Id = Id(0x00fa_b51c_5c20_11ed);

/// Labels of the nodes under `id` with nothing under them (the text drawn in a row), joined:
/// a row's or cell's name for a screen reader, from what it shows.
pub(crate) fn leaf_text(ui: &Ui, id: Id) -> String {
    let t = &ui.ctx.access;
    let mut words: Vec<&str> = Vec::new();
    for n in t.descendants(id) {
        if n.children.is_empty() && !n.label.is_empty() {
            words.push(&n.label);
        }
    }
    words.join(" ")
}

impl Ui<'_> {
    /// Asks the scroll area this UI is in (the innermost one, in the same popup or dialog) to
    /// scroll `rect` into sight this frame: a tree's item moved to with the keyboard, say. What it
    /// can't show (at its end, or partly out of sight itself) it asks of the area round it. A
    /// request no scroll area in that popup or dialog takes is dropped (see `Ui::reveal`).
    pub fn scroll_to_rect(&mut self, rect: Rect) {
        let frame = self.ctx.memory.frame;
        let req = self.ctx.state::<ScrollRequest>(SCROLL_REQUEST);
        req.seq += 1;
        req.frame = frame;
        req.rect = Some(rect);
    }

    /// The scroll request made since `seq` (while a scroll area's content was drawn), taken.
    pub(crate) fn take_scroll_request(&mut self, seq: u64) -> Option<Rect> {
        let frame = self.ctx.memory.frame;
        let req = self.ctx.state::<ScrollRequest>(SCROLL_REQUEST);
        if req.seq == seq || req.frame != frame {
            return None;
        }
        req.rect.take()
    }

    /// The scroll requests made so far (for `take_scroll_request`).
    pub(crate) fn scroll_request_seq(&mut self) -> u64 {
        self.ctx.state::<ScrollRequest>(SCROLL_REQUEST).seq
    }

    /// A list of `options.rows` rows in a scroll area of its own, drawing only the rows in view
    /// (`row` runs once for each, in a UI of the row's size), however many there are. Rows are
    /// chosen by clicking (Ctrl+click and Shift+click with `multi_select`) and with the keys
    /// while the list has focus: Up, Down, Page Up, Page Down, Home and End move the keyboard
    /// row and keep it in view (Shift extends the choice, Ctrl moves without choosing, Space
    /// chooses, Ctrl+A chooses all), Enter or a double-click activates a row. The list is one
    /// stop in the Tab order. Scroll offsets (and measured heights) are kept under `id_source`.
    ///
    /// For a screen reader it's a list box of options (a list of items when not selectable),
    /// holding only the rows in view, each with its place in the whole list. A row's name is
    /// the text drawn in it.
    pub fn virtual_list(&mut self, id_source: impl Hash, options: ListOptions, selection: &mut Selection, mut row: impl FnMut(&mut Ui, &ListRow)) -> ListResponse {
        let id = self.make_id(("virtual_list", id_source));
        let roles = if options.selectable { ListRoles { list: Role::ListBox, row: Role::ListBoxOption } } else { ListRoles { list: Role::List, row: Role::ListItem } };
        self.list_core(id, &options, roles, selection, &mut row)
    }

    /// The virtual list itself (tables use it with their own roles).
    pub(crate) fn list_core(&mut self, id: Id, opts: &ListOptions, roles: ListRoles, selection: &mut Selection, row: &mut dyn FnMut(&mut Ui, &ListRow)) -> ListResponse {
        let theme = self.theme().clone();
        let total = opts.rows;
        // (Sizes from the app made sane once, here: a height that isn't one is the theme's)
        let est = row_height(opts.row_height.unwrap_or(theme.row_height), theme.row_height);
        let start = self.cursor();
        let w = self.available_width();
        let h = if opts.height.is_finite() { opts.height } else { self.fill_height() }.max(0.0);
        let view = Rect::from_min_size(start, vec2(w, h));
        // (What can be seen of this UI: in a popup or a dialog, the window, not the whole clip)
        let seen_clip = self.seen_clip();
        // (Taken, not cloned, and put back at the end: a measured list's heights are long)
        let mut st = std::mem::take(self.ctx.state::<ListMemory>(id));
        let mut out = ListResponse::default();
        if opts.selectable {
            selection.truncate(total);
        } else {
            selection.clear();
        }

        // Where each row starts, down the whole list
        let measured = opts.measured;
        if measured {
            st.heights.resize(total, est);
        }
        let top_of = |st: &ListMemory, i: usize| if measured { st.heights.top(i) } else { i as f64 * est as f64 };
        let height_of = |st: &ListMemory, i: usize| if measured { st.heights.get(i) } else { est };
        // (Back after its heights were forgotten: at the row that was at its top. Kept while it
        // comes back with no rows, as a list does while it's loaded, 2026-12-03: it went to the
        // top then)
        if total > 0
            && let Some((row, into)) = st.anchor.take()
        {
            st.offset = top_of(&st, row.min(total)) + into;
        }
        // The row at `y` down the list (the last when past its end)
        let row_at_y = |st: &ListMemory, y: f64| if measured { st.heights.rows_above(y) } else { (y / est as f64).floor().max(0.0) as usize };
        let content_h = top_of(&st, total);
        // The part of the view in sight (`sight` down from its top, `sight_h` tall): all of it,
        // unless the list is taller than the scroll area or the window it's in, or partly out of
        // it. The keys keep the keyboard row in sight and page by what's in sight, so the rows a
        // page passes are the rows drawn (none of it in sight: the whole view)
        let (sight, sight_h) = {
            let (top, bottom) = (seen_clip.min.y.max(view.min.y), seen_clip.max.y.min(view.max.y));
            if bottom > top { ((top - view.min.y) as f64, bottom - top) } else { (0.0, h) }
        };
        let page = ((sight_h / est).floor() as usize).max(1);
        let max_offset = scroll_range(content_h, h as f64);
        // A page from row `f` of a measured list, by the heights of the rows in sight: down, the
        // row at the sight's bottom with `f` at its top; up, the row at its top with `f` at its
        // bottom (one row at least), and no further than the rows `seen`. It's found after the
        // rows are drawn, with `f` scrolled to the edge it starts from (by the list, or by the
        // scroll area round it, frames later): the rows a page passes are measured then, where
        // before they were guesses (a page of rows taller than the guess skipped rows never
        // seen), and where `f` can't be taken to that edge (near the ends) a page goes only as
        // far as the rows drawn
        let paged = |st: &ListMemory, (down, f): (bool, usize), seen: &Range<usize>| {
            if down {
                row_at_y(st, top_of(st, f) + sight_h as f64).min(seen.end.saturating_sub(1)).max(f.saturating_add(1))
            } else {
                row_at_y(st, (top_of(st, f) + height_of(st, f) as f64 - sight_h as f64).max(0.0)).max(seen.start).min(f.saturating_sub(1))
            }
        };
        // (No limit but the list's own, for a page another key this frame goes on from)
        let every_row = 0..total;
        // The offset that keeps row `c` in sight as `keep` says (from where the list is now)
        let aim = |st: &ListMemory, c: usize, keep: Keep| {
            let (t, b) = (top_of(st, c), top_of(st, c) + height_of(st, c) as f64);
            match keep {
                Keep::Top => t - sight,
                Keep::Bottom => b - sight_h as f64 - sight,
                Keep::Near if t < st.offset + sight || b - t > sight_h as f64 => t - sight,
                Keep::Near if b > st.offset + sight + sight_h as f64 => b - sight_h as f64 - sight,
                Keep::Near => st.offset,
            }
        };
        let edge = |down: bool| if down { Keep::Top } else { Keep::Bottom };
        // (A page waiting from last frame goes on, or is where the next key goes on from)
        let mut paging = st.paging.take().filter(|p| p.1 < total);
        // The row at the top of the view when scrolled to `offset` (half a point's slack, for
        // an offset a key left on a row's top)
        let row_at = |st: &ListMemory, offset: f64| row_at_y(st, offset + 0.5);

        // The keyboard, while the list has focus (not while it's disabled, when it gives focus
        // up, nor behind a dialog or out of sight)
        let focused = self.ctx.has_focus(id) && self.enabled;
        let mut scroll_to: Option<(usize, Keep)> = None;
        // (Keys acted on this frame: the scroll area round the list hasn't been asked for the
        // row they went to yet)
        let mut moved = false;
        // (The row a key this frame took to the top of a plain list: the next goes on from it,
        // as the scroll area round it scrolls only once the frame is drawn)
        let mut plain_top: Option<usize> = None;
        if focused && total > 0 && self.keys_reach(view) {
            let m = self.modifiers();
            let cur = selection.cursor();
            let last = total - 1;
            let plain = !(m.command || m.ctrl || m.alt);
            // Each press in the order made (a frame may hold several): the arrows, the page
            // keys, Home and End move; on a selectable list with a keyboard row, Space selects
            // it, Enter activates it, the menu key (or Shift+F10) opens its menu, and Ctrl+A
            // selects every row of a multi-select list
            loop {
                let acts = opts.selectable && selection.cursor().is_some();
                let all = opts.selectable && opts.multi_select && m.matches(crate::input::Modifiers::COMMAND);
                let ours = |e: &InputEvent| match e {
                    // (Ctrl or Command move a multi-select list's keyboard row; otherwise, and
                    // with Alt, they're the app's shortcuts)
                    InputEvent::Key(Key::Up | Key::Down | Key::PageUp | Key::PageDown | Key::Home | Key::End) => plain || (!m.alt && opts.multi_select),
                    InputEvent::Key(Key::Space | Key::ContextMenu) => acts,
                    InputEvent::Key(Key::Enter) => acts && plain,
                    InputEvent::Key(Key::F10) => acts && m.shift,
                    InputEvent::Key(Key::A) => all,
                    _ => false,
                };
                let Some(InputEvent::Key(key)) = self.take_event(ours) else { break };
                moved = true;
                // (A key after a page goes on from the row the page goes to)
                if !matches!(key, Key::PageUp | Key::PageDown) && let Some(p) = paging.take() {
                    let to = paged(&st, p, &every_row).min(last);
                    if opts.selectable {
                        choose(selection, to, m, opts.multi_select);
                        out.selection_changed = true;
                        scroll_to = Some((to, Keep::Near));
                    } else {
                        st.offset = clamp_offset(aim(&st, to, Keep::Top), max_offset);
                        plain_top = Some(to);
                        scroll_to = Some((to, Keep::Top));
                    }
                }
                if key == Key::A {
                    selection.select_all(total);
                    out.selection_changed = true;
                    continue;
                }
                if let (Key::Space | Key::Enter | Key::ContextMenu | Key::F10, Some(c)) = (key, selection.cursor()) {
                    match key {
                        Key::Space => {
                            if m.command && opts.multi_select {
                                selection.toggle(c);
                            } else {
                                selection.select_only(c);
                            }
                            out.selection_changed = true;
                        }
                        Key::Enter => out.activated = Some(c),
                        _ => {
                            // As a right-click: the row is chosen first, unless it already is
                            // (the keyboard can be on a row that isn't, after Ctrl+arrows)
                            if !selection.is_selected(c) {
                                selection.select_only(c);
                                out.selection_changed = true;
                            }
                            out.context_menu = Some(c);
                        }
                    }
                    continue;
                }
                if !opts.selectable {
                    // A plain list scrolls a row, a page, or to an end, from the row at the top
                    // of what's in sight, where the wheel or the scrollbar left it: the row it
                    // goes to is taken to the top of the sight (the last row to the bottom), by
                    // the list or the scroll area round it (kept there while measured rows turn
                    // out taller, then no longer)
                    st.follow = None;
                    let t = plain_top.unwrap_or_else(|| row_at(&st, st.offset + sight)).min(last);
                    if measured && matches!(key, Key::PageUp | Key::PageDown) {
                        // (Another page this frame goes on from where the last one goes)
                        let f = paging.map_or(t, |p| paged(&st, p, &every_row).min(last));
                        let down = key == Key::PageDown;
                        paging = Some((down, f));
                        (scroll_to, plain_top) = (None, None);
                        st.offset = clamp_offset(aim(&st, f, edge(down)), max_offset);
                        continue;
                    }
                    let top = match key {
                        Key::Up => t.saturating_sub(1),
                        Key::Down => (t + 1).min(last),
                        Key::PageUp => t.saturating_sub(page),
                        Key::PageDown => t.saturating_add(page).min(last),
                        Key::Home => 0,
                        _ => last,
                    };
                    let keep = if key == Key::End { Keep::Bottom } else { Keep::Top };
                    st.offset = clamp_offset(aim(&st, top, keep), max_offset);
                    plain_top = (keep == Keep::Top).then_some(top);
                    scroll_to = Some((top, keep));
                    continue;
                }
                let c = selection.cursor().or(cur);
                if let (true, Key::PageUp | Key::PageDown, Some(c)) = (measured, key, c) {
                    let f = paging.map_or(c, |p| paged(&st, p, &every_row).min(last));
                    let down = key == Key::PageDown;
                    paging = Some((down, f));
                    st.follow = None;
                    scroll_to = None;
                    st.offset = clamp_offset(aim(&st, f, edge(down)), max_offset);
                    continue;
                }
                let to = match (key, c) {
                    (Key::Home, _) => 0,
                    (Key::End, _) => last,
                    (_, None) => 0,
                    (Key::Up, Some(c)) => c.saturating_sub(1),
                    (Key::Down, Some(c)) => (c + 1).min(last),
                    (Key::PageUp, Some(c)) => c.saturating_sub(page),
                    (_, Some(c)) => c.saturating_add(page).min(last),
                };
                choose(selection, to, m, opts.multi_select);
                out.selection_changed = true;
                scroll_to = Some((to, Keep::Near));
            }
        }
        // The row kept in sight: the one a page goes from, at the edge it starts from, or the
        // one the keys went to, or the one followed since
        if scroll_to.is_none()
            && let Some(r) = opts.reveal.filter(|&r| r < total)
        {
            scroll_to = Some((r, Keep::Near));
        }
        let followed = scroll_to.is_none() && paging.is_none();
        let mut target = paging.map(|(down, f)| (f, edge(down))).or(scroll_to).or(st.follow).filter(|&(c, _)| c < total);
        // (The scroll area round the list moved other than it was asked to, or further: the
        // user scrolled it, and the row is no longer followed, or it would be taken back)
        if let Some((top, dy)) = st.followed_from.take()
            && followed && !moved {
                let d = view.min.y - top;
                let (least, most) = if dy > 0.0 { (-dy, 0.0) } else { (0.0, -dy) };
                if d < least - 0.5 || d > most + 0.5 {
                    st.follow = None;
                    target = None;
                }
            }
        if let Some((c, keep)) = target {
            st.offset = aim(&st, c, keep);
        }

        // The wheel scrolls the list under the pointer, or the scroll area round it when the
        // list can't scroll; either way the row is no longer kept in sight, nor a page waiting
        // to be taken to its edge (or the list would scroll back to it, undoing the wheel)
        let turned = self.wheel_over(seen_clip.intersect(&view)).y != 0.0;
        if max_offset > 0.0 {
            let dy = self.take_wheel_y(view);
            if dy != 0.0 {
                st.offset -= dy as f64;
            }
        }
        if turned {
            st.follow = None;
            // (A key this frame still goes where it went)
            if !moved {
                paging = None;
            }
            if followed || !moved {
                target = None;
            }
        }
        st.offset = clamp_offset(st.offset, max_offset);
        // That row not where it's kept in sight (the list's own scrolling can't take it there:
        // near its ends, or a list taller than the scroll area it's in): the scroll area round
        // it is asked to scroll there, and it's drawn there next frame. It's followed until it
        // is, unless the area doesn't move (at its end, or none takes the request)
        let mut asked = None;
        if let Some((c, keep)) = target {
            let y = view.min.y + (top_of(&st, c) - st.offset) as f32;
            let rect = Rect::from_min_size(vec2(view.min.x, y), vec2(w, height_of(&st, c)));
            let dy = outer_scroll(rect, keep, view, seen_clip);
            let stuck = !moved && st.asked.is_some_and(|a| (a - dy).abs() < 0.5);
            if dy.abs() > 0.5 && !stuck {
                // (What it shows moved by `dy`: the area scrolls by that much)
                self.scroll_to_rect(Rect::from_min_max(vec2(view.min.x, seen_clip.min.y + dy), vec2(view.max.x, seen_clip.max.y + dy)));
                self.ctx.output.needs_repaint = true;
                asked = Some(dy);
            }
        }
        st.asked = asked;

        // The rows in view
        let bar_w = theme.scrollbar_width;
        let rows_w = if max_offset > 0.0 { w - bar_w - 2.0 } else { w };
        self.access_node(id, view, roles.list, opts.label);
        // Only the rows that can be seen: in the list's view and in what's shown of it (a list
        // taller than the scroll area it's in, or partly scrolled out of it, draws only the
        // rows in sight, never every row its own height holds)
        let list_clip = seen_clip.intersect(&view);
        let (seen_top, seen_bottom) = (list_clip.min.y.max(view.min.y), list_clip.max.y.min(view.max.y));
        // (None of it seen: no rows)
        let seen_bottom = if seen_bottom > seen_top { seen_bottom } else { f32::NEG_INFINITY };
        let first = if total == 0 || seen_bottom == f32::NEG_INFINITY {
            0
        } else {
            row_at_y(&st, st.offset + (seen_top - view.min.y) as f64).min(total - 1)
        };
        let saved = (self.clip, self.access_parent);
        self.clip = list_clip;
        self.access_parent = id;
        let mut remeasured = false;
        // (Where rows are drawn is near the view, so f32 again)
        let mut y = view.min.y + (top_of(&st, first) - st.offset) as f32;
        let mut i = first;
        let mut active_row = None;
        // A row a screen reader asked to see, scrolled to next frame
        let mut reveal = None;
        while i < total && y < seen_bottom {
            let rh = height_of(&st, i);
            let row_id = id.with(("row", i));
            let rect = Rect::from_min_size(vec2(view.min.x, y), vec2(rows_w, rh));
            let selected = opts.selectable && selection.is_selected(i);
            let current = focused && selection.cursor() == Some(i) && opts.selectable;
            let bg = self.ctx.painter.placeholder(self.layer, list_clip);
            self.access_node(row_id, rect, roles.row, "");
            let inner = Rect::from_min_max(rect.min + vec2(4.0, 2.0), vec2(rect.max.x - 4.0, if measured { rect.min.y + 1e5 } else { rect.max.y }));
            let drawn_h = {
                // (Its ids from the row's: not one of this UI's, whose count would change with
                // the rows drawn, moving every id after the list)
                let mut child = self.child_ui_with_id(inner, Direction::Vertical, row_id.with("ui"));
                child.access_parent = row_id;
                if !measured {
                    child.clip = list_clip.intersect(&rect);
                }
                row(&mut child, &ListRow { index: i, selected, current, rect });
                let used = child.used_rect();
                if used.height() > 0.0 { used.max.y - rect.min.y + 2.0 } else { est }
            };
            let rh = if measured {
                // (Measured once, here: what was drawn can be as tall as anything)
                let drawn_h = row_height(drawn_h, est);
                if st.heights.get(i) != drawn_h {
                    remeasured |= (st.heights.get(i) - drawn_h).abs() > 0.5;
                    st.heights.set(i, drawn_h);
                }
                drawn_h
            } else {
                rh
            };
            let rect = Rect::from_min_size(rect.min, vec2(rows_w, rh));
            let r = self.interact(rect, row_id, Sense::CLICK_NO_TAB);
            if r.pressed || r.secondary_clicked {
                self.ctx.request_focus(id);
            }
            // (A row that isn't chosen lets its text be selected, as a log's lines are)
            if !opts.selectable {
                self.let_text_select(row_id);
            }
            // (A disabled list's rows can be seen, not chosen)
            let asked = self.take_access_request(row_id, |a| matches!(a, AccessAction::Click | AccessAction::ShowContextMenu));
            if self.take_scroll_into_view(row_id) || asked.is_some() {
                reveal = Some(i);
            }
            if opts.selectable {
                let m = self.modifiers();
                if r.clicked || asked == Some(AccessAction::Click) {
                    if r.clicked && m.shift && opts.multi_select {
                        selection.select_range_to(i);
                    } else if r.clicked && m.command && opts.multi_select {
                        selection.toggle(i);
                    } else {
                        selection.select_only(i);
                    }
                    out.selection_changed = true;
                }
                if r.secondary_clicked || asked == Some(AccessAction::ShowContextMenu) {
                    if !selection.is_selected(i) {
                        selection.select_only(i);
                        out.selection_changed = true;
                    }
                    out.context_menu = Some(i);
                }
            }
            if r.clicked {
                out.clicked = Some(i);
            }
            if r.double_clicked {
                out.activated = Some(i);
            }
            let selected = opts.selectable && selection.is_selected(i);
            let color = if selected {
                theme.selection
            } else if r.hovered {
                theme.header_bg
            } else {
                Color::TRANSPARENT
            };
            self.ctx.painter.fill_placeholder(self.layer, bg, rect, color, theme.radius);
            if current {
                self.paint_stroke(rect.expand(-1.0), theme.focus_ring, theme.radius, 1.0);
                active_row = Some(row_id);
            }
            let label = leaf_text(self, row_id);
            let enabled = self.enabled;
            let node = self.access(&r, roles.row, &label);
            node.rect = rect;
            // (Places past what a u32 holds are said as its last)
            let place = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
            node.position = Some((place(i.saturating_add(1)), place(total)));
            if opts.selectable {
                node.selected = Some(selected);
                node.context_menu = enabled;
            }
            y += rh;
            i += 1;
        }
        let seen = first.min(i)..i;
        out.visible = seen.clone();
        (self.clip, self.access_parent) = saved;
        let reveal = reveal.map(|r| (r, Keep::Near));
        match paging {
            // A page whose row the scroll area round the list is taking to the edge it goes
            // from: it waits for it
            Some(p) if asked.is_some() => {
                st.paging = Some(p);
                st.follow = reveal;
                self.ctx.output.needs_repaint = true;
            }
            // A page, from the heights of the rows just drawn: the keyboard row moved to it and
            // kept in view, or a plain list scrolled to it
            Some(p) => {
                let to = paged(&st, p, &seen).min(total - 1);
                if opts.selectable {
                    choose(selection, to, self.modifiers(), opts.multi_select);
                    out.selection_changed = true;
                    st.follow = reveal.or(Some((to, Keep::Near)));
                } else {
                    st.offset = clamp_offset(aim(&st, to, Keep::Top), (top_of(&st, total) - h as f64).max(0.0));
                    st.follow = reveal.or(Some((to, Keep::Top)));
                }
                self.ctx.output.needs_repaint = true;
            }
            // The row kept in sight is followed while the rows round it are measured, and
            // while the scroll area round the list is taking it into sight
            None => st.follow = reveal.or(target.filter(|_| remeasured || asked.is_some())),
        }
        if st.follow.is_some() {
            // (Drawn again to scroll to it with the heights measured now)
            self.ctx.output.needs_repaint = true;
        }
        st.followed_from = st.follow.map(|_| (view.min.y, asked.unwrap_or(0.0)));

        // The list as one widget, in the Tab order, behind its rows
        let rows_rect = Rect::from_min_size(view.min, vec2(rows_w, h));
        let resp = self.interact(rows_rect, id, Sense::CLICK);
        if resp.pressed {
            self.ctx.request_focus(id);
        }
        if !opts.selectable {
            self.let_text_select(id);
        }
        {
            let node = self.access(&resp, roles.list, opts.label);
            node.rect = view;
            node.active_descendant = active_row;
        }

        // Measured rows taller or shorter than they were taken to be: the scroll range and the
        // scrollbar go by them now, and the rows are drawn again by them next frame (with room
        // for the scrollbar, when they no longer fit)
        let (content_h, max_offset) = if measured && remeasured {
            let content_h = top_of(&st, total);
            let max = scroll_range(content_h, h as f64);
            if max != max_offset {
                self.ctx.output.needs_repaint = true;
            }
            (content_h, max)
        } else {
            (content_h, max_offset)
        };

        // The scrollbar
        if max_offset > 0.0 {
            let track = Rect::from_min_max(vec2(view.max.x - bar_w, view.min.y), view.max);
            let tr = self.scrollbar(id.with("bar"), track, false, content_h, &mut st.offset, &mut st.drag_start_offset);
            if tr.pressed {
                // (Moved by hand: no longer kept at a row the keys went to)
                st.follow = None;
            }
        }
        *self.ctx.state::<ListMemory>(id) = st;
        self.allocate(vec2(w, h));
        out.response = Response { changed: out.selection_changed, ..resp };
        out
    }
}

/// The keyboard row moved to `to`: chosen alone, or the choice extended to it with Shift, or
/// not chosen with Ctrl (lists that choose many).
fn choose(selection: &mut Selection, to: usize, m: crate::input::Modifiers, multi: bool) {
    if m.shift && multi {
        selection.select_range_to(to);
    } else if m.command && multi {
        selection.set_cursor(Some(to));
    } else {
        selection.select_only(to);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::InputEvent;
    use crate::geom::vec2;
    use crate::harness::Harness;
    use crate::input::Modifiers;
    use std::cell::Cell;
    use crate::access::AccessNode;

    struct State {
        sel: Selection,
        drawn: usize,
        activated: Option<usize>,
        menu: Option<usize>,
    }

    fn list(rows: usize, multi: bool) -> Harness<'static, State> {
        Harness::new_state(
            move |ui, s: &mut State| {
                let mut opts = ListOptions::new("Files", rows).height(240.0);
                if multi {
                    opts = opts.multi_select();
                }
                let r = ui.virtual_list("files", opts, &mut s.sel, |ui, row| {
                    s.drawn += 1;
                    ui.label(&format!("Row {}", row.index));
                });
                s.activated = s.activated.or(r.activated);
                s.menu = s.menu.or(r.context_menu);
            },
            State { sel: Selection::new(), drawn: 0, activated: None, menu: None },
        )
    }

    fn chosen(h: &Harness<State>) -> Vec<usize> {
        h.state().sel.selected().collect()
    }

    /// 100,000 rows: only those in view are drawn and in the tree, each saying where it is in
    /// the whole list.
    #[test]
    fn only_the_rows_in_view_are_drawn() {
        let mut h = list(100_000, false);
        h.state_mut().drawn = 0;
        h.step();
        let drawn = h.state().drawn;
        assert!(drawn > 0 && drawn <= 12, "a 240 point list of 24 point rows draws about 10: {drawn}");
        let options = h.all(Role::ListBoxOption);
        assert_eq!(options.len(), drawn);
        assert_eq!(options[0].position, Some((1, 100_000)));
        assert_eq!(h.get(Role::ListBox, "Files").children.len(), drawn);
        // Scrolled to the end, the last rows are drawn and no more
        let view = h.get(Role::ListBox, "Files").rect;
        // (A frame's wheel is held to a million points, so the 2.4 million point list takes three)
        for _ in 0..3 {
            h.scroll_at(view.center(), vec2(0.0, -1.0e6));
        }
        let last = h.get(Role::ListBoxOption, "Row 99999");
        assert_eq!(last.position, Some((100_000, 100_000)));
        assert!(h.query(Role::ListBoxOption, "Row 0").is_none());
        assert!(h.all(Role::ListBoxOption).len() <= 12);
    }

    #[test]
    fn a_row_the_app_reveals_is_scrolled_into_sight() {
        let reveal = std::rc::Rc::new(Cell::new(None::<usize>));
        let asked = reveal.clone();
        let mut h = Harness::new(move |ui| {
            let mut opts = ListOptions::new("Log", 1000).height(240.0).not_selectable();
            if let Some(i) = asked.take() {
                opts = opts.reveal(i);
            }
            ui.virtual_list("log", opts, &mut Selection::new(), |ui, row| {
                ui.label(&format!("Line {}", row.index));
            });
        });
        h.step();
        assert!(h.query(Role::ListItem, "Line 500").is_none());
        reveal.set(Some(500));
        h.step();
        h.step();
        assert!(!h.get(Role::ListItem, "Line 500").offscreen, "brought into sight");
        // Left alone after, it stays where it went
        h.step();
        assert!(h.query(Role::ListItem, "Line 500").is_some());
    }

    #[test]
    fn the_keys_move_the_choice_and_keep_it_in_view() {
        let mut h = list(1000, false);
        h.click(Role::ListBoxOption, "Row 2");
        assert_eq!(chosen(&h), vec![2]);
        assert_eq!(h.focused().map(|n| n.role), Some(Role::ListBox), "the list takes focus");
        h.press(Key::Down).press(Key::Down);
        assert_eq!(chosen(&h), vec![4]);
        h.press(Key::Up);
        assert_eq!(chosen(&h), vec![3]);
        h.press(Key::End);
        assert_eq!(chosen(&h), vec![999]);
        let last = h.get(Role::ListBoxOption, "Row 999");
        assert!(last.selected == Some(true) && !last.offscreen, "scrolled to it");
        let list = h.get(Role::ListBox, "Files");
        assert_eq!(list.active_descendant, Some(last.id), "a screen reader is told the row the keyboard is on");
        h.press(Key::PageUp);
        let c = h.state().sel.cursor().unwrap();
        assert!((985..999).contains(&c), "a page up: {c}");
        assert!(h.query(Role::ListBoxOption, &format!("Row {c}")).is_some_and(|n| !n.offscreen));
        h.press(Key::Home);
        assert_eq!(chosen(&h), vec![0]);
        h.get(Role::ListBoxOption, "Row 0");
        h.press(Key::Enter);
        assert_eq!(h.state().activated, Some(0));
    }

    #[test]
    fn ctrl_and_shift_choose_several() {
        let mut h = list(50, true);
        h.click(Role::ListBoxOption, "Row 1");
        h.hold(Modifiers { ctrl: true, command: true, ..Default::default() });
        h.click(Role::ListBoxOption, "Row 3");
        assert_eq!(chosen(&h), vec![1, 3]);
        h.click(Role::ListBoxOption, "Row 1");
        assert_eq!(chosen(&h), vec![3], "Ctrl+click again unchooses");
        h.hold(Modifiers::SHIFT);
        h.click(Role::ListBoxOption, "Row 6");
        assert_eq!(chosen(&h), vec![1, 2, 3, 4, 5, 6], "from the last row clicked");
        h.press(Key::Down);
        assert_eq!(chosen(&h), vec![1, 2, 3, 4, 5, 6, 7], "Shift+Down extends it");
        h.hold(Modifiers::NONE);
        h.shortcut(Modifiers::COMMAND, Key::A);
        assert_eq!(h.state().sel.len(), 50);
        h.press(Key::Down);
        assert_eq!(chosen(&h), vec![8], "an arrow alone chooses one");
        assert!(h.all(Role::ListBoxOption).iter().filter(|n| n.selected == Some(true)).count() == 1);
    }

    #[test]
    fn a_right_click_chooses_the_row_and_asks_for_its_menu() {
        let mut h = list(20, false);
        h.right_click(Role::ListBoxOption, "Row 5");
        assert_eq!(chosen(&h), vec![5]);
        assert_eq!(h.state().menu, Some(5));
        h.double_click(Role::ListBoxOption, "Row 6");
        assert_eq!(h.state().activated, Some(6));
    }

    #[test]
    fn the_menu_key_chooses_the_keyboards_row_before_asking_for_its_menu() {
        let mut h = list(20, true);
        h.click(Role::ListBoxOption, "Row 2");
        h.hold(Modifiers { ctrl: true, command: true, ..Default::default() });
        h.press(Key::Down);
        h.hold(Modifiers::NONE);
        assert_eq!((chosen(&h), h.state().sel.cursor()), (vec![2], Some(3)), "Ctrl+Down moves without choosing");
        h.hold(Modifiers::SHIFT).press(Key::F10).hold(Modifiers::NONE);
        assert_eq!(h.state().menu, Some(3));
        assert_eq!(chosen(&h), vec![3], "the menu's row is the one chosen");
        // A row already among those chosen keeps them all
        h.hold(Modifiers::SHIFT).press(Key::Down).hold(Modifiers::NONE);
        h.state_mut().menu = None;
        h.press(Key::ContextMenu);
        assert_eq!(h.state().menu, Some(4));
        assert_eq!(chosen(&h), vec![3, 4]);
    }

    #[test]
    fn a_screen_reader_is_offered_a_rows_menu_and_can_scroll_a_row_into_view() {
        let mut h = Harness::new_state(
            |ui, sel: &mut Selection| {
                ui.virtual_list("files", ListOptions::new("Files", 100).height(100.0).row_height(30.0), sel, |ui, row| {
                    ui.label(&format!("Row {}", row.index));
                });
            },
            Selection::new(),
        );
        assert!(h.get(Role::ListBoxOption, "Row 0").context_menu, "a chosen list's rows have menus");
        let view = h.get(Role::ListBox, "Files").rect;
        let in_view = |h: &Harness<Selection>| {
            let row = h.get(Role::ListBoxOption, "Row 3").rect;
            view.intersect(&row) == row
        };
        assert!(!in_view(&h), "cut off at the bottom");
        h.request(Role::ListBoxOption, "Row 3", AccessAction::ScrollIntoView);
        assert!(in_view(&h), "scrolled into view");
        assert!(h.state().is_empty(), "seeing a row doesn't choose it");
        let plain = Harness::new_state(|ui, sel: &mut Selection| { ui.virtual_list("log", ListOptions::new("Log", 5).not_selectable(), sel, |ui, row| { ui.label(&format!("Line {}", row.index)); }); }, Selection::new());
        assert!(!plain.get(Role::ListItem, "Line 0").context_menu, "a plain list's rows have none");
    }

    #[test]
    fn tab_reaches_the_list_once() {
        let mut h = Harness::new_state(
            |ui, sel: &mut Selection| {
                ui.button("Before");
                ui.virtual_list("l", ListOptions::new("Things", 30).height(100.0), sel, |ui, row| {
                    ui.label(&format!("Thing {}", row.index));
                });
                ui.button("After");
            },
            Selection::new(),
        );
        h.press(Key::Tab);
        h.press(Key::Tab);
        assert_eq!(h.focused().map(|n| n.label), Some("Things".into()));
        h.press(Key::Down);
        assert_eq!(h.state().cursor(), Some(0), "the first key lands on the first row");
        h.press(Key::Tab);
        assert_eq!(h.focused().map(|n| n.label), Some("After".into()), "its rows aren't tab stops");
    }

    #[test]
    fn measured_rows_take_the_height_of_what_is_drawn() {
        let drawn = Cell::new(0usize);
        let mut h = Harness::new_state(
            |ui, sel: &mut Selection| {
                ui.virtual_list("log", ListOptions::new("Log", 10_000).height(300.0).measured(), sel, |ui, row| {
                    drawn.set(drawn.get() + 1);
                    ui.label(&format!("Line {}", row.index));
                    if row.index % 2 == 0 {
                        ui.label("details");
                        ui.label("more details");
                    }
                });
            },
            Selection::new(),
        );
        h.step();
        // Taller rows: fewer fit than at the guessed height
        let shown = h.all(Role::ListBoxOption).iter().filter(|n| !n.offscreen).count();
        assert!(shown < 300 / 24, "{shown}");
        h.click(Role::ListBoxOption, "Line 0 details more details");
        h.press(Key::End);
        h.wait_for(|t| t.find(Role::ListBoxOption, "Line 9999").is_some_and(|n| !n.offscreen)).unwrap();
        h.steps(3);
        assert!(!h.get(Role::ListBoxOption, "Line 9999").offscreen, "it stays in view once measured");
        drawn.set(0);
        h.step();
        assert!(drawn.get() < 30, "{}", drawn.get());
    }

    #[test]
    fn a_plain_list_scrolls_with_the_keys() {
        let mut h = Harness::new_state(
            |ui, sel: &mut Selection| {
                ui.virtual_list("log", ListOptions::new("Output", 500).height(120.0).not_selectable(), sel, |ui, row| {
                    ui.label(&format!("Line {}", row.index));
                });
            },
            Selection::new(),
        );
        assert!(h.query(Role::ListItem, "Line 0").is_some_and(|n| n.selected.is_none()));
        h.click(Role::ListItem, "Line 1");
        assert!(h.state().is_empty(), "nothing is chosen");
        h.press(Key::End);
        h.get(Role::ListItem, "Line 499");
        h.press(Key::Home);
        h.get(Role::ListItem, "Line 0");
    }

    #[test]
    fn a_selection_forgets_rows_past_the_end() {
        let mut s = Selection::new();
        s.select_only(2);
        s.select_range_to(8);
        assert_eq!(s.selected().collect::<Vec<_>>(), (2..=8).collect::<Vec<_>>());
        s.truncate(5);
        assert_eq!((s.len(), s.cursor()), (3, Some(4)));
    }

    /// The first row drawn in the list labelled `label` (its place, from 1).
    fn first_drawn(h: &Harness<bool>, role: Role, label: &str) -> u32 {
        let list = h.get(role, label);
        list.children.iter().filter_map(|c| h.tree().get(*c)).filter_map(|n| n.position).map(|p| p.0).min().unwrap()
    }

    fn plain(ui: &mut Ui, name: &str, height: f32) {
        let mut sel = Selection::new();
        ui.virtual_list(name, ListOptions::new(name, 500).height(height).not_selectable(), &mut sel, |ui, row| {
            ui.label(&format!("{name} {}", row.index));
        });
    }

    #[test]
    fn the_keys_scroll_a_plain_list_from_where_the_wheel_left_it() {
        let mut h = Harness::new_state(|ui, _: &mut bool| plain(ui, "Log", 240.0), false);
        let rh = h.ctx().theme.row_height;
        let view = h.get(Role::List, "Log").rect;
        h.click_at(view.center());
        h.scroll_at(view.center(), vec2(0.0, -(rh * 40.0 + 5.0)));
        assert_eq!(first_drawn(&h, Role::List, "Log"), 41);
        h.press(Key::Down);
        assert_eq!(first_drawn(&h, Role::List, "Log"), 42, "a row on from where it was");
        h.press(Key::Up).press(Key::Up);
        assert_eq!(first_drawn(&h, Role::List, "Log"), 40);
        h.press(Key::End);
        let end = first_drawn(&h, Role::List, "Log");
        h.press(Key::Up);
        assert_eq!(first_drawn(&h, Role::List, "Log"), end - 1, "Up from the end moves it");
    }

    struct Gated {
        sel: Selection,
        enabled: bool,
        menu: Option<usize>,
        activated: Option<usize>,
    }

    fn gated_chosen(h: &Harness<Gated>) -> Vec<usize> {
        h.state().sel.selected().collect()
    }

    fn gated() -> Harness<'static, Gated> {
        Harness::new_state(
            |ui, s: &mut Gated| {
                ui.add_enabled(s.enabled, |ui| {
                    let r = ui.virtual_list("files", ListOptions::new("Files", 50).height(200.0), &mut s.sel, |ui, row| {
                        ui.label(&format!("Row {}", row.index));
                    });
                    s.menu = s.menu.or(r.context_menu);
                    s.activated = s.activated.or(r.activated);
                });
            },
            Gated { sel: Selection::new(), enabled: true, menu: None, activated: None },
        )
    }

    #[test]
    fn a_list_disabled_takes_no_keys_even_on_the_frame_it_is_disabled() {
        let mut h = gated();
        h.click(Role::ListBoxOption, "Row 2");
        assert_eq!(gated_chosen(&h), vec![2]);
        // Disabled on the frame the keys come
        h.state_mut().enabled = false;
        // (A frame takes every key it's given, not one: the widget's own order)
        h.ctx().whole_input = true;
        h.events(vec![InputEvent::Key(Key::Down), InputEvent::Key(Key::End), InputEvent::Key(Key::Enter), InputEvent::Key(Key::ContextMenu)], Modifiers::NONE);
        assert_eq!(gated_chosen(&h), vec![2], "the keys chose nothing");
        assert_eq!((h.state().activated, h.state().menu), (None, None));
    }

    #[test]
    fn a_screen_reader_can_see_a_disabled_lists_rows_but_not_choose_them() {
        let mut h = gated();
        h.state_mut().enabled = false;
        h.step();
        assert!(!h.get(Role::ListBoxOption, "Row 1").context_menu, "no menu offered");
        h.request(Role::ListBoxOption, "Row 1", AccessAction::Click);
        h.request(Role::ListBoxOption, "Row 3", AccessAction::ShowContextMenu);
        assert!(h.state().sel.is_empty(), "nothing chosen");
        assert_eq!(h.state().menu, None);
        let view = h.get(Role::ListBox, "Files").rect;
        let in_view = |h: &Harness<Gated>| {
            let row = h.get(Role::ListBoxOption, "Row 8").rect;
            view.intersect(&row) == row
        };
        assert!(!in_view(&h), "cut off at the bottom");
        h.request(Role::ListBoxOption, "Row 8", AccessAction::ScrollIntoView);
        assert!(in_view(&h), "but rows are still scrolled to");
    }

    #[test]
    fn a_list_scrolled_out_of_sight_takes_no_keys() {
        let mut h = Harness::new_state(
            |ui, sel: &mut Selection| {
                ui.scroll_area("page", 200.0, |ui| {
                    ui.virtual_list("short", ListOptions::new("Short", 3).height(150.0), sel, |ui, row| {
                        ui.label(&format!("Row {}", row.index));
                    });
                    for k in 0..40 {
                        ui.label(&format!("Below {k}"));
                    }
                });
            },
            Selection::new(),
        );
        h.click(Role::ListBoxOption, "Row 0");
        assert_eq!(h.state().first(), Some(0));
        let view = h.get(Role::ListBox, "Short").rect;
        h.scroll_at(view.center(), vec2(0.0, -400.0));
        h.step();
        assert!(h.query(Role::ListBox, "Short").is_none_or(|n| n.offscreen), "scrolled away");
        h.press(Key::Down);
        assert_eq!(h.state().first(), Some(0), "the keys chose nothing out of sight");
    }

    #[test]
    fn measured_rows_that_overflow_get_a_scrollbar_without_waiting_for_input() {
        // Five rows guessed to fit; drawn, each is three lines and they don't
        let mut h = Harness::new_state(
            |ui, sel: &mut Selection| {
                ui.virtual_list("log", ListOptions::new("Log", 5).height(150.0).measured(), sel, |ui, row| {
                    ui.label(&format!("Line {}", row.index));
                    ui.label("details");
                    ui.label("more details");
                });
            },
            Selection::new(),
        );
        assert!(h.output().needs_repaint, "the frame that measured them asks for another");
        h.step();
        assert!(!h.output().needs_repaint, "and only one");
        // The scrollbar is there to drag
        let view = h.get(Role::ListBox, "Log").rect;
        h.drag_at(vec2(view.max.x - 2.0, view.min.y + 2.0), vec2(view.max.x - 2.0, view.max.y + 50.0), 4);
        assert!(!h.get(Role::ListBoxOption, "Line 4 details more details").offscreen, "dragged to the end");
        assert!(h.query(Role::ListBoxOption, "Line 0 details more details").is_none_or(|n| n.offscreen));
    }

    #[test]
    fn a_right_button_drag_on_the_scrollbar_doesnt_scroll() {
        use crate::input::{ButtonState, UiInput};
        let mut h = list(1000, false);
        let view = h.get(Role::ListBox, "Files").rect;
        let (from, to) = (vec2(view.max.x - 2.0, view.min.y + 2.0), vec2(view.max.x - 2.0, view.min.y + 120.0));
        h.hover_at(from);
        h.run(UiInput { pointer: Some(from), secondary: ButtonState { down: true, pressed: true, released: false }, ..Default::default() });
        h.run(UiInput { pointer: Some(to), secondary: ButtonState { down: true, pressed: false, released: false }, ..Default::default() });
        h.run(UiInput { pointer: Some(to), secondary: ButtonState { down: false, pressed: false, released: true }, ..Default::default() });
        h.step();
        assert!(!h.get(Role::ListBoxOption, "Row 0").offscreen, "still at the top");
    }

    #[test]
    fn row_heights_are_found_and_changed_in_a_long_list() {
        let mut rows = RowHeights::default();
        rows.resize(1_000_000, 20.0);
        assert_eq!(rows.heights.len(), 1_000_000);
        assert_eq!(rows.top(1_000_000), 20_000_000.0);
        assert_eq!(rows.rows_above(20.0 * 500_000.0 + 3.0), 500_000);
        assert_eq!(rows.rows_above(0.0), 0);
        // Rows measured at other heights move every row after them
        rows.set(10, 50.0);
        rows.set(999_999, 5.0);
        rows.set(10, 70.0);
        assert_eq!(rows.top(10), 200.0);
        assert_eq!(rows.top(11), 270.0);
        assert_eq!(rows.top(12), 290.0);
        assert_eq!(rows.rows_above(269.0), 10, "in row 10");
        assert_eq!(rows.rows_above(270.0), 11, "row 11 starts there");
        assert_eq!(rows.top(1_000_000), 20_000_000.0 + 50.0 - 15.0);
        assert_eq!(rows.rows_above(1.0e12), 1_000_000, "past the end");
        // Against adding them up, after shrinking and growing again, and with heights that
        // don't add up exactly in f32: each row is found at its own top
        rows.resize(37, 20.0);
        rows.resize(100, 9.0);
        let check = |rows: &RowHeights| {
            let mut y = 0.0f64;
            for i in 0..100 {
                assert!((rows.top(i) - y).abs() < 1e-6, "row {i}: {} {y}", rows.top(i));
                assert_eq!(rows.rows_above(rows.top(i)), i, "row {i}");
                y += rows.get(i) as f64;
            }
        };
        for (i, h) in [(3, 4.0), (36, 100.0), (64, 1.0), (99, 33.0)] {
            rows.set(i, h);
        }
        check(&rows);
        for i in 0..100 {
            rows.set(i, 17.3 + (i % 7) as f32 * 0.37);
        }
        check(&rows);
    }

    #[test]
    fn measured_rows_that_change_height_are_found_where_they_are_now() {
        let mut h = Harness::new_state(
            |ui, tall: &mut bool| {
                let mut sel = Selection::new();
                ui.virtual_list("log", ListOptions::new("Log", 200_000).height(240.0).measured().not_selectable(), &mut sel, |ui, row| {
                    ui.label(&format!("Line {}", row.index));
                    if *tall {
                        ui.label("more");
                    }
                });
            },
            false,
        );
        let view = h.get(Role::List, "Log").rect;
        h.click_at(view.center());
        h.press(Key::PageDown).press(Key::PageDown);
        let at = first_drawn_rows(&h);
        // Every row drawn grows: the rows in view are measured again, and the keys go on from them
        *h.state_mut() = true;
        h.steps(2);
        assert_eq!(first_drawn_rows(&h), at, "the same row at the top");
        h.press(Key::Down);
        assert_eq!(first_drawn_rows(&h), at + 1);
        h.press(Key::End);
        h.wait_for(|t| t.find(Role::ListItem, "Line 199999 more").is_some_and(|n| !n.offscreen)).unwrap();
    }

    fn first_drawn_rows(h: &Harness<bool>) -> u32 {
        first_drawn(h, Role::List, "Log")
    }

    #[test]
    fn the_wheel_scrolls_lists_in_a_dialog_and_not_behind_it() {
        let mut h = Harness::new_state(
            |ui, open: &mut bool| {
                plain(ui, "Behind", 200.0);
                ui.dialog(open, "Pick", |ui| plain(ui, "Inside", 100.0));
            },
            true,
        );
        h.set_size(vec2(400.0, 700.0));
        h.step();
        let behind = h.get(Role::List, "Behind").rect;
        h.scroll_at(vec2(behind.center().x, behind.min.y + 10.0), vec2(0.0, -100.0));
        assert_eq!(first_drawn(&h, Role::List, "Behind"), 1, "under the dialog's backdrop");
        let inside = h.get(Role::List, "Inside").rect;
        h.scroll_at(inside.center(), vec2(0.0, -100.0));
        assert!(first_drawn(&h, Role::List, "Inside") > 1);
        // Closed, the list behind it scrolls
        *h.state_mut() = false;
        h.step();
        h.scroll_at(vec2(behind.center().x, behind.min.y + 10.0), vec2(0.0, -100.0));
        assert!(first_drawn(&h, Role::List, "Behind") > 1);
    }

    #[test]
    fn the_keys_scroll_a_plain_list_a_row_at_a_time_however_far_down() {
        let mut h = Harness::new_state(|ui, _: &mut bool| {
            let mut sel = Selection::new();
            ui.virtual_list("log", ListOptions::new("Log", 1_000_000).height(240.0).row_height(28.8).not_selectable(), &mut sel, |ui, row| {
                ui.label(&format!("Log {}", row.index));
            });
        }, false);
        let view = h.get(Role::List, "Log").rect;
        h.click_at(view.center());
        h.scroll_at(view.center(), vec2(0.0, -(393_210.0f32 * 28.8)));
        let at = first_drawn(&h, Role::List, "Log");
        for k in 1..=12 {
            h.press(Key::Down);
            assert_eq!(first_drawn(&h, Role::List, "Log"), at + k, "Down {k}");
        }
        h.press(Key::End);
        h.get(Role::ListItem, "Log 999999");
        let end = first_drawn(&h, Role::List, "Log");
        h.press(Key::Up);
        assert_eq!(first_drawn(&h, Role::List, "Log"), end - 1);
    }

    #[test]
    fn rows_past_what_a_u32_counts_are_reached_and_placed() {
        let total = u32::MAX as usize + 1;
        let mut h = Harness::new_state(move |ui, _: &mut bool| {
            let mut sel = Selection::new();
            ui.virtual_list("log", ListOptions::new("Log", total).height(240.0).not_selectable(), &mut sel, |ui, row| {
                ui.label(&format!("Log {}", row.index));
            });
        }, false);
        let view = h.get(Role::List, "Log").rect;
        h.click_at(view.center());
        h.press(Key::End);
        let last = h.get(Role::ListItem, &format!("Log {}", total - 1));
        assert_eq!(last.position, Some((u32::MAX, u32::MAX)), "said as the last a u32 holds");
        assert!(!last.offscreen);
        h.press(Key::Up);
        h.get(Role::ListItem, &format!("Log {}", total - 2));
    }

    #[test]
    fn a_page_down_a_plain_list_made_taller_than_any_screen_stays_in_the_list() {
        // Scrolled a row, then made far taller than its rows (a page of rows a usize can't hold)
        let mut h = Harness::new_state(|ui, tall: &mut bool| {
            let mut sel = Selection::new();
            let height = if *tall { 1.0e30 } else { 100.0 };
            ui.virtual_list("log", ListOptions::new("Log", 50).height(height).not_selectable(), &mut sel, |ui, row| {
                ui.label(&format!("Log {}", row.index));
            });
        }, false);
        let view = h.get(Role::List, "Log").rect;
        h.click_at(view.center());
        h.press(Key::Down);
        assert!(h.query(Role::ListItem, "Log 0").is_none_or(|n| n.offscreen), "scrolled a row");
        *h.state_mut() = true;
        h.press(Key::PageDown);
        assert!(!h.get(Role::ListItem, "Log 0").offscreen, "every row fits now");
    }

    #[test]
    fn a_page_of_a_list_taller_than_any_screen_moves_to_the_end() {
        let mut h = Harness::new_state(|ui, sel: &mut Selection| {
            ui.virtual_list("files", ListOptions::new("Files", 10).height(1.0e30), sel, |ui, row| {
                ui.label(&format!("Row {}", row.index));
            });
        }, Selection::new());
        h.click(Role::ListBoxOption, "Row 2");
        h.press(Key::PageDown);
        assert_eq!(h.state().first(), Some(9));
    }

    #[test]
    fn a_measured_row_drawn_endlessly_tall_leaves_the_list_whole() {
        let mut h = Harness::new_state(|ui, endless: &mut bool| {
            let mut sel = Selection::new();
            let endless = *endless;
            ui.virtual_list("log", ListOptions::new("Log", 50).height(240.0).measured().not_selectable(), &mut sel, |ui, row| {
                ui.label(&format!("Line {}", row.index));
                if endless && row.index == 1 {
                    let at = ui.cursor();
                    ui.reserve(Rect::from_min_max(at, vec2(at.x + 1.0, f32::INFINITY)));
                }
            });
        }, true);
        h.step();
        *h.state_mut() = false;
        h.steps(2);
        // Measured again as it is now: the rows after it are where they are, and reached
        let view = h.get(Role::List, "Log").rect;
        h.click_at(view.center());
        h.press(Key::End);
        let last = h.get(Role::ListItem, "Line 49");
        assert!(!last.offscreen && last.rect.min.y.is_finite());
        h.press(Key::Home);
        h.get(Role::ListItem, "Line 2");
    }

    #[test]
    fn row_and_list_heights_that_arent_sizes_still_draw_rows() {
        let drawn_with = |row_height: Option<f32>, height: f32| {
            let mut h = Harness::new_state(move |ui, s: &mut (Selection, usize)| {
                let mut opts = ListOptions::new("Files", 1000).height(height);
                opts.row_height = row_height;
                s.1 = 0;
                ui.virtual_list("files", opts, &mut s.0, |ui, row| {
                    s.1 += 1;
                    ui.label(&format!("Row {}", row.index));
                });
            }, (Selection::new(), 0));
            // Pressed on the scrollbar's thumb, at the top
            let view = h.get(Role::ListBox, "Files").rect;
            let bar_w = h.ctx().theme.scrollbar_width;
            let p = vec2(view.max.x - bar_w * 0.5, view.min.y + 3.0);
            h.drag_at(p, p, 1);
            h.step();
            assert!(h.query(Role::ListBoxOption, "Row 0").is_some(), "{row_height:?} {height}: the first row drawn");
            h.state().1
        };
        let normal = drawn_with(None, 240.0);
        assert_eq!(drawn_with(Some(f32::INFINITY), 240.0), normal, "the theme's row height");
        assert_eq!(drawn_with(Some(f32::NAN), 240.0), normal);
        assert_eq!(drawn_with(Some(1.0e37), 240.0), 1, "as tall as a row can be");
        assert!(drawn_with(None, f32::NAN) > 0, "a height that isn't one fills the room");
    }

    #[test]
    fn choosing_every_row_of_millions_keeps_one_run() {
        let mut h = Harness::new_state(|ui, sel: &mut Selection| {
            ui.virtual_list("f", ListOptions::new("Files", 20_000_000).height(240.0).multi_select(), sel, |ui, row| {
                ui.label(&format!("R{}", row.index));
            });
        }, Selection::new());
        h.click(Role::ListBoxOption, "R3");
        h.shortcut(Modifiers::COMMAND, Key::A);
        let s = h.state();
        assert_eq!((s.len(), s.runs()), (20_000_000, 1));
        assert!(s.is_selected(19_999_999) && !s.is_selected(20_000_000));
        // A row taken out and put back, the list cut short
        let s = h.state_mut();
        s.toggle(5);
        assert_eq!((s.len(), s.runs(), s.is_selected(5)), (19_999_999, 2, false));
        s.toggle(5);
        assert_eq!((s.len(), s.runs()), (20_000_000, 1));
        s.toggle(7);
        s.truncate(10);
        assert_eq!(s.selected().collect::<Vec<_>>(), vec![0, 1, 2, 3, 4, 5, 6, 8, 9]);
        assert_eq!((s.len(), s.runs(), s.first()), (9, 2, Some(0)));
        s.truncate(7);
        assert_eq!((s.len(), s.runs()), (7, 1));
        s.truncate(0);
        assert!(s.is_empty() && s.runs() == 0);
        // Chosen one by one, rows next to each other join
        let mut a = Selection::new();
        for i in [4, 2, 3, 9] {
            a.toggle(i);
        }
        assert_eq!((a.len(), a.runs()), (4, 2));
        let mut b = Selection::new();
        b.select_only(2);
        b.select_range_to(4);
        b.toggle(9);
        b.set_cursor(a.cursor());
        assert_eq!(a.selected().collect::<Vec<_>>(), b.selected().collect::<Vec<_>>());
    }

    #[test]
    fn home_right_after_end_in_a_measured_list_goes_to_the_top() {
        let log = || Harness::new_state(|ui, _: &mut bool| {
            let mut sel = Selection::new();
            // (Rows guessed taller than they're drawn: those at the end are measured as End
            // reaches them)
            ui.virtual_list("log", ListOptions::new("Log", 200).height(240.0).row_height(60.0).measured().not_selectable(), &mut sel, |ui, row| {
                ui.label(&format!("Line {}", row.index));
            });
        }, false);
        let mut h = log();
        let view = h.get(Role::List, "Log").rect;
        h.click_at(view.center());
        h.press(Key::End);
        h.press(Key::Home);
        assert_eq!(first_drawn(&h, Role::List, "Log"), 1);
        // Nor does it pull back a press on the scrollbar's track
        let mut h = log();
        h.click_at(view.center());
        h.press(Key::End);
        let bar_w = h.ctx().theme.scrollbar_width;
        let p = vec2(view.max.x - bar_w * 0.5, view.min.y + 1.0);
        h.drag_at(p, p, 1);
        h.step();
        assert_eq!(first_drawn(&h, Role::List, "Log"), 1);
    }

    #[test]
    fn a_wheel_that_isnt_a_number_leaves_the_list_where_it_can_draw() {
        let mut h = list(1000, false);
        let view = h.get(Role::ListBox, "Files").rect;
        h.scroll_at(view.center(), vec2(0.0, f32::NAN));
        h.step();
        h.get(Role::ListBoxOption, "Row 0");
        h.scroll_at(view.center(), vec2(0.0, -240.0));
        assert!(h.query(Role::ListBoxOption, "Row 0").is_none(), "and the wheel scrolls it after");
    }

    /// Rows drawn in one frame by a list of a million rows of `height` inside a 400 point
    /// scroll area, and the harness (stepped once more).
    fn in_a_scroll_area(height: f32) -> (usize, Harness<'static, State>) {
        let mut h = Harness::new_state(
            move |ui, s: &mut State| {
                ui.scroll_area("page", 400.0, |ui| {
                    ui.virtual_list("files", ListOptions::new("Files", 1_000_000).height(height), &mut s.sel, |ui, row| {
                        s.drawn += 1;
                        ui.label(&format!("Row {}", row.index));
                    });
                });
            },
            State { sel: Selection::new(), drawn: 0, activated: None, menu: None },
        );
        h.state_mut().drawn = 0;
        h.step();
        (h.state().drawn, h)
    }

    /// A list far taller than the scroll area it's in draws only the rows in sight, not every
    /// row its own height holds (a 100,000 point list in a 400 point area drew 4,167 rows a frame).
    #[test]
    fn a_list_taller_than_its_scroll_area_draws_only_the_rows_in_sight() {
        let (drawn, mut h) = in_a_scroll_area(100_000.0);
        assert!(drawn > 0 && drawn <= 20, "400 points of 24 point rows: {drawn}");
        // The area scrolled partway down (the wheel over its scrollbar, not the list), the rows
        // drawn are the ones in sight there
        let view = h.get(Role::ScrollView, "").rect;
        h.scroll_at(vec2(view.max.x - 2.0, view.center().y), vec2(0.0, -50_000.0));
        h.state_mut().drawn = 0;
        h.step();
        let drawn = h.state().drawn;
        assert!(drawn > 0 && drawn <= 20, "{drawn}");
        let rows = h.all(Role::ListBoxOption);
        assert!(rows.iter().all(|r| !r.offscreen), "every row drawn is in sight");
        assert!(h.query(Role::ListBoxOption, "Row 0").is_none());
    }

    /// A list filling the height left, inside a scroll area, is as tall as the area shows (the
    /// area's content goes on a million points down): its own scrolling reaches its last row.
    #[test]
    fn a_list_filling_a_scroll_area_is_as_tall_as_it_shows() {
        let (drawn, mut h) = in_a_scroll_area(f32::INFINITY);
        assert!(drawn > 0 && drawn <= 20, "{drawn}");
        h.click(Role::ListBoxOption, "Row 0");
        h.press(Key::End);
        let last = h.get(Role::ListBoxOption, "Row 999999");
        assert!(!last.offscreen, "End brings the last row into sight");
    }

    /// Row `n` is the keyboard row, drawn in sight, and the list's active row for a screen reader.
    fn keyboard_row_in_sight<S>(h: &mut Harness<S>, n: usize) {
        h.steps(2);
        let row = h.query(Role::ListBoxOption, &format!("Row {n}")).unwrap_or_else(|| panic!("Row {n} isn't drawn"));
        assert!(!row.offscreen, "Row {n} is out of sight");
        let id = row.id;
        assert_eq!(h.get(Role::ListBox, "Files").active_descendant, Some(id), "Row {n} is the active row");
    }

    /// The keys keep the keyboard row in sight in a list taller than the scroll area it's in:
    /// Down went on to rows below the area, never drawn, with no active row.
    #[test]
    fn the_keys_keep_the_keyboard_row_in_sight_in_a_list_taller_than_its_scroll_area() {
        let (_, mut h) = in_a_scroll_area(2000.0);
        h.click(Role::ListBoxOption, "Row 0");
        for _ in 0..30 {
            h.press(Key::Down);
        }
        assert_eq!(h.state().sel.cursor(), Some(30));
        keyboard_row_in_sight(&mut h, 30);
        h.press(Key::PageDown);
        let c = h.state().sel.cursor().unwrap();
        assert!(c > 30 && c <= 30 + 400 / 20, "a page of what's in sight: {c}");
        keyboard_row_in_sight(&mut h, c);
        h.press(Key::End);
        keyboard_row_in_sight(&mut h, 999_999);
        h.press(Key::Home);
        keyboard_row_in_sight(&mut h, 0);
    }

    /// A list taller than the scroll area it's in, with no scrolling of its own (its rows fit
    /// its height): the keys scroll the area to the keyboard row.
    #[test]
    fn the_keys_scroll_the_area_round_a_list_that_cant_scroll_itself() {
        let mut h = Harness::new_state(
            |ui, sel: &mut Selection| {
                ui.scroll_area("page", 400.0, |ui| {
                    ui.virtual_list("files", ListOptions::new("Files", 50).height(2000.0), sel, |ui, row| {
                        ui.label(&format!("Row {}", row.index));
                    });
                });
            },
            Selection::new(),
        );
        h.step();
        h.click(Role::ListBoxOption, "Row 0");
        for _ in 0..30 {
            h.press(Key::Down);
        }
        keyboard_row_in_sight(&mut h, 30);
        h.press(Key::End);
        keyboard_row_in_sight(&mut h, 49);
        h.press(Key::Home);
        keyboard_row_in_sight(&mut h, 0);
    }

    /// Page Down in a measured list taller than the scroll area it's in pages by the rows in
    /// sight, which are measured, not by its whole height of rows never drawn (guesses).
    #[test]
    fn page_down_in_a_measured_list_taller_than_its_scroll_area_pages_by_what_is_in_sight() {
        let mut h = Harness::new_state(
            |ui, sel: &mut Selection| {
                ui.scroll_area("page", 400.0, |ui| {
                    ui.virtual_list("files", ListOptions::new("Files", 10_000).height(2000.0).measured(), sel, |ui, row| {
                        ui.label(&format!("Row {}", row.index));
                        ui.label("and a second line");
                    });
                });
            },
            Selection::new(),
        );
        h.steps(3);
        h.click(Role::ListBoxOption, "Row 0 and a second line");
        h.press(Key::PageDown);
        h.steps(3);
        let c = h.state().cursor().unwrap();
        let in_sight = h.all(Role::ListBoxOption).iter().filter(|r| !r.offscreen).count();
        assert!(c > 0 && c <= in_sight, "a page of the {in_sight} rows in sight: {c}");
        let row = h.get(Role::ListBoxOption, &format!("Row {c} and a second line"));
        assert!(!row.offscreen);
    }

    /// A list in a measured list's row (whose UI goes a hundred thousand points down) draws only
    /// the rows in sight.
    #[test]
    fn a_list_in_a_measured_row_draws_only_the_rows_in_sight() {
        let inner = std::rc::Rc::new(Cell::new(0usize));
        let count = inner.clone();
        let mut h = Harness::new_state(
            move |ui, s: &mut (Selection, Selection)| {
                ui.virtual_list("outer", ListOptions::new("Outer", 1).measured().height(240.0), &mut s.0, |ui, _| {
                    ui.virtual_list("inner", ListOptions::new("Inner", 100_000).not_selectable(), &mut s.1, |ui, row| {
                        count.set(count.get() + 1);
                        ui.label(&format!("Line {}", row.index));
                    });
                });
            },
            (Selection::new(), Selection::new()),
        );
        h.step();
        inner.set(0);
        h.step();
        assert!(inner.get() > 0 && inner.get() <= 15, "240 points of rows: {}", inner.get());
    }

    /// Measured lists with ids made from data (`.1`, changing) and one the user scrolled, all
    /// drawn while `.0`.
    fn lists_from_data(ui: &mut Ui, s: &mut (bool, usize)) {
        if !s.0 {
            return;
        }
        let mut sel = Selection::new();
        for (name, id) in [("Log", 0), ("Preview", s.1 + 1)] {
            ui.virtual_list(id, ListOptions::new(name, 5_000).height(240.0).measured().not_selectable(), &mut sel, |ui, row| {
                ui.label(&format!("Line {}", row.index));
                if row.index % 2 == 0 {
                    ui.label("more");
                }
            });
        }
    }

    fn list_memories<'a>(h: &'a mut Harness<(bool, usize)>) -> Vec<&'a ListMemory> {
        h.ctx().memory.data.values().filter_map(|v| v.downcast_ref::<ListMemory>()).collect()
    }

    #[test]
    fn lists_not_drawn_for_a_while_keep_only_where_they_were_scrolled() {
        let mut h = Harness::new_state(lists_from_data, (true, 0));
        h.ctx().memory.forget_after = 8;
        let view = h.get(Role::List, "Log").rect;
        h.scroll_at(view.center(), vec2(0.0, -2_000.0));
        h.steps(2);
        let at = first_drawn_from(&h);
        assert!(at > 1);
        for n in 1..30 {
            h.state_mut().1 = n;
            h.step();
        }
        h.state_mut().0 = false;
        h.steps(40);
        let kept = list_memories(&mut h);
        assert_eq!(kept.len(), 1, "only the list scrolled is kept");
        assert!(kept[0].heights.heights.is_empty(), "its measured heights are forgotten");
        h.state_mut().0 = true;
        h.step();
        assert_eq!(first_drawn_from(&h), at, "it comes back at the row it was scrolled to");
    }

    /// A list back with no rows for a while (loading) keeps the row it was at for when they
    /// come (2026-12-03: it went back to its top).
    #[test]
    fn a_list_back_with_no_rows_keeps_its_place_for_when_they_come() {
        let mut h = Harness::new_state(
            |ui, s: &mut (bool, usize)| {
                if s.0 {
                    let mut sel = Selection::new();
                    ui.virtual_list(0, ListOptions::new("Log", s.1).height(240.0).measured().not_selectable(), &mut sel, |ui, row| {
                        ui.label(&format!("Line {}", row.index));
                    });
                }
            },
            (true, 5_000),
        );
        h.ctx().memory.forget_after = 8;
        let view = h.get(Role::List, "Log").rect;
        h.scroll_at(view.center(), vec2(0.0, -2_000.0));
        h.steps(2);
        let at = first_drawn_from(&h);
        assert!(at > 1);
        h.state_mut().0 = false;
        h.steps(40);
        *h.state_mut() = (true, 0);
        h.steps(3);
        // (Not drawn again for a while, empty: still kept)
        h.state_mut().0 = false;
        h.steps(40);
        *h.state_mut() = (true, 5_000);
        h.step();
        assert_eq!(first_drawn_from(&h), at, "back at the row it was at");
    }

    fn first_drawn_from(h: &Harness<(bool, usize)>) -> u32 {
        let list = h.get(Role::List, "Log");
        list.children.iter().filter_map(|c| h.tree().get(*c)).filter_map(|n| n.position).map(|p| p.0).min().unwrap()
    }

    #[test]
    fn a_scroll_request_is_not_kept_once_nothing_asks_for_one() {
        let mut h = Harness::new_state(
            |ui, ask: &mut bool| {
                if *ask {
                    ui.scroll_to_rect(Rect::from_min_size(vec2(0.0, 0.0), vec2(10.0, 10.0)));
                }
            },
            true,
        );
        h.ctx().memory.forget_after = 8;
        h.step();
        assert!(h.ctx().memory.data.contains_key(&SCROLL_REQUEST));
        *h.state_mut() = false;
        h.steps(40);
        assert!(!h.ctx().memory.data.contains_key(&SCROLL_REQUEST));
    }

    /// The rows of a list in sight, by index (from their place in the list).
    fn in_sight<S>(h: &Harness<S>, role: Role) -> Vec<usize> {
        h.all(role).into_iter().filter(|n| !n.offscreen).filter_map(|n| n.position).map(|p| p.0 as usize - 1).collect()
    }

    /// Measured rows five lines tall: Page Down and Page Up go by their heights, a view at a
    /// time, never past rows that weren't seen (they went by the guessed row height, a dozen
    /// rows a page where three fit).
    #[test]
    fn page_keys_move_a_measured_list_a_view_of_its_rows_at_a_time() {
        let mut h = Harness::new_state(|ui, sel: &mut Selection| {
            ui.virtual_list("log", ListOptions::new("Log", 1000).height(300.0).measured(), sel, |ui, row| {
                ui.label(&format!("Row {}", row.index));
                for _ in 0..4 {
                    ui.label("more");
                }
            });
        }, Selection::new());
        h.steps(3);
        h.click(Role::ListBoxOption, "Row 0 more more more more");
        // Every row a page passes is in sight before it or after it
        let page = |h: &mut Harness<Selection>, key: Key| {
            let (c, before) = (h.state().cursor().unwrap(), in_sight(h, Role::ListBoxOption));
            h.press(key);
            h.steps(2);
            let (to, after) = (h.state().cursor().unwrap(), in_sight(h, Role::ListBoxOption));
            let passed = if to > c { c..=to } else { to..=c };
            assert!(to != c && after.contains(&to), "from {c} to {to}, seeing {after:?}");
            assert!(passed.clone().all(|r| before.contains(&r) || after.contains(&r)), "from {c} to {to}: seen {before:?} then {after:?}");
            to
        };
        let mut c = 0;
        for _ in 0..6 {
            let to = page(&mut h, Key::PageDown);
            assert!(to > c);
            c = to;
        }
        for _ in 0..4 {
            let to = page(&mut h, Key::PageUp);
            assert!(to < c);
            c = to;
        }
        // And up from the end, where the rows above haven't been measured
        h.press(Key::End);
        h.wait_for(|t| t.all(Role::ListBoxOption).iter().any(|n| n.position == Some((1000, 1000)) && !n.offscreen)).unwrap();
        assert_eq!(h.state().cursor(), Some(999));
        for _ in 0..3 {
            page(&mut h, Key::PageUp);
        }
    }

    /// The same for a plain measured list, scrolled a view of its rows at a time.
    #[test]
    fn page_keys_scroll_a_plain_measured_list_a_view_of_its_rows_at_a_time() {
        let mut h = Harness::new(|ui| {
            let mut sel = Selection::new();
            ui.virtual_list("log", ListOptions::new("Log", 1000).height(300.0).measured().not_selectable(), &mut sel, |ui, row| {
                ui.label(&format!("Row {}", row.index));
                for _ in 0..4 {
                    ui.label("more");
                }
            });
        });
        h.steps(3);
        let view = h.get(Role::List, "Log").rect;
        h.click_at(view.center());
        for _ in 0..5 {
            let seen = in_sight(&h, Role::ListItem);
            h.press(Key::PageDown);
            h.steps(2);
            let now = in_sight(&h, Role::ListItem);
            assert!(now[0] > seen[0] && now[0] <= seen.iter().max().unwrap() + 1, "seeing {seen:?}, then {now:?}");
        }
        for _ in 0..3 {
            let seen = in_sight(&h, Role::ListItem);
            h.press(Key::PageUp);
            h.steps(2);
            let now = in_sight(&h, Role::ListItem);
            assert!(now[0] < seen[0] && now.iter().max().unwrap() + 1 >= seen[0], "seeing {seen:?}, then {now:?}");
        }
    }

    #[test]
    fn keys_in_one_frame_move_a_list_in_the_order_pressed() {
        // From Row 5: what `keys` leave (the keyboard's row, what's chosen, activated, the menu
        // asked for), in one frame (as the context gives them, or all in it) or one frame each
        let run = |keys: &[Key], together: bool, whole: bool| {
            let mut h = list(1000, false);
            h.click(Role::ListBoxOption, "Row 5");
            if together {
                h.ctx().whole_input = whole;
                h.events(keys.iter().map(|&k| InputEvent::Key(k)).collect(), Modifiers::NONE);
            } else {
                for &k in keys {
                    h.press(k);
                }
            }
            h.steps(2);
            (h.state().sel.cursor(), chosen(&h), h.state().activated, h.state().menu)
        };
        assert_eq!(run(&[Key::Home, Key::Down], true, true).0, Some(1), "Home, then Down from the first row");
        for keys in [
            [Key::Home, Key::Down].as_slice(),
            &[Key::PageDown, Key::Up],
            &[Key::End, Key::PageUp, Key::Down],
            &[Key::Down, Key::Enter],
            &[Key::Enter, Key::Down],
            &[Key::ContextMenu, Key::Up],
            &[Key::PageDown, Key::Enter],
            &[Key::Up, Key::ContextMenu],
            &[Key::PageDown, Key::Space, Key::Home],
        ] {
            let apart = run(keys, false, false);
            assert_eq!(run(keys, true, false), apart, "{keys:?}");
            assert_eq!(run(keys, true, true), apart, "{keys:?} all in one frame");
        }
    }

    #[test]
    fn two_pages_in_one_frame_of_a_measured_list_go_two_views_on() {
        let run = |together: bool, whole: bool| {
            let mut h = Harness::new_state(
                |ui, sel: &mut Selection| {
                    ui.virtual_list("log", ListOptions::new("Log", 1000).height(300.0).measured(), sel, |ui, row| {
                        ui.label(&format!("Row {}", row.index));
                        for _ in 0..9 {
                            ui.label("more");
                        }
                    });
                },
                Selection::new(),
            );
            h.steps(3);
            h.click_at(h.get(Role::ListBox, "Log").rect.min + vec2(20.0, 10.0));
            if together {
                h.ctx().whole_input = whole;
                h.events(vec![InputEvent::Key(Key::PageDown), InputEvent::Key(Key::PageDown)], Modifiers::NONE);
            } else {
                h.press(Key::PageDown).steps(2);
                h.press(Key::PageDown);
            }
            h.steps(2);
            h.state().cursor()
        };
        let apart = run(false, false);
        assert!(apart > Some(1), "{apart:?}");
        assert_eq!(run(true, false), apart);
        assert_eq!(run(true, true), apart, "all in one frame");
    }

    /// A list the keys are tested in: `rows` rows in a list `height` tall, in a 400 point scroll
    /// area or on its own, its rows measured (each two lines, taller than the guess) or not,
    /// choosing rows or not, a list or a table of one column.
    #[derive(Clone, Copy, Debug)]
    struct KeyCase {
        rows: usize,
        height: f32,
        area: bool,
        measured: bool,
        selectable: bool,
        table: bool,
    }

    type KeyState = (Option<super::super::table::TableSort>, Selection);

    fn key_case(k: KeyCase) -> Harness<'static, KeyState> {
        Harness::new_state(
            move |ui, s: &mut KeyState| {
                let draw = |ui: &mut Ui, s: &mut KeyState| {
                    let mut opts = ListOptions::new("Files", k.rows).height(k.height);
                    if k.measured {
                        opts = opts.measured();
                    }
                    if !k.selectable {
                        opts = opts.not_selectable();
                    }
                    let row = |ui: &mut Ui, i: usize| {
                        ui.label(&format!("Row {i}"));
                        if k.measured {
                            ui.label("and a second line");
                        }
                    };
                    if k.table {
                        let cols = [super::super::table::Column::new("name", "Name", 300.0)];
                        ui.table("t", opts, &cols, &mut s.0, &mut s.1, |ui, c| row(ui, c.row));
                    } else {
                        ui.virtual_list("files", opts, &mut s.1, |ui, r| row(ui, r.index));
                    }
                };
                if k.area {
                    ui.scroll_area("page", 400.0, |ui| draw(ui, s));
                } else {
                    draw(ui, s);
                }
            },
            (None, Selection::new()),
        )
    }

    /// Frames until none is asked for: within 30 (a list asking for frames for good is a bug).
    fn settle<S>(h: &mut Harness<S>) {
        for _ in 0..30 {
            if !h.step().needs_repaint {
                return;
            }
        }
        panic!("still asking for frames 30 frames on");
    }

    /// What's in sight of a key case's list: its node, and its rows (index, node), each with
    /// whether it's in sight at all and whether all of it is.
    fn sight(h: &Harness<KeyState>, k: KeyCase) -> (AccessNode, Vec<(usize, AccessNode, bool, bool)>) {
        let (list, row) = match (k.table, k.selectable) {
            (true, _) => (Role::Group, Role::Row),
            (false, true) => (Role::ListBox, Role::ListBoxOption),
            (false, false) => (Role::List, Role::ListItem),
        };
        // (A table's rows are under a group of its own)
        let list = h.all(list).into_iter().find(|n| n.children.iter().filter_map(|c| h.tree().get(*c)).any(|c| c.role == row)).expect("the list");
        // (In the harness's window)
        let mut seen = list.rect.intersect(&Rect::from_min_size(vec2(0.0, 0.0), vec2(800.0, 600.0)));
        if k.area {
            let area = h.all(Role::ScrollView).into_iter().find(|n| (n.rect.height() - 400.0).abs() < 0.01).expect("the scroll area");
            seen = seen.intersect(&area.rect);
        }
        let mut rows: Vec<_> = h
            .all(row)
            .into_iter()
            .filter_map(|n| n.position.map(|p| (p.0 as usize - 1, n)))
            .map(|(i, n)| {
                let shown = n.rect.min.y.max(seen.min.y) < n.rect.max.y.min(seen.max.y) - 0.5;
                let whole = n.rect.min.y >= seen.min.y - 0.5 && n.rect.max.y <= seen.max.y + 0.5;
                (i, n, shown, whole)
            })
            .collect();
        rows.sort_by_key(|r| r.0);
        (list, rows)
    }

    /// The rows of a key case's list in sight (any of them).
    fn rows_seen(h: &Harness<KeyState>, k: KeyCase) -> Vec<usize> {
        sight(h, k).1.into_iter().filter(|r| r.2).map(|r| r.0).collect()
    }

    /// After a key: the frames settle, and the keyboard row `c` (of a list that chooses) is
    /// drawn, all of it in sight, and the list's active row.
    fn keyboard_row_shown(h: &mut Harness<KeyState>, k: KeyCase, c: usize, what: &str) {
        settle(h);
        let (list, rows) = sight(h, k);
        let row = rows.iter().find(|r| r.0 == c).unwrap_or_else(|| panic!("{k:?} {what}: row {c} isn't drawn"));
        assert!(row.3, "{k:?} {what}: row {c} isn't all in sight");
        assert_eq!(list.active_descendant, Some(row.1.id), "{k:?} {what}: row {c} isn't the active row");
    }

    /// A key case's list, focused (not clicked: the pointer over a row asks for frames, for a
    /// tooltip), on its first row when it chooses rows.
    fn focused_case(k: KeyCase) -> Harness<'static, KeyState> {
        let mut h = key_case(k);
        settle(&mut h);
        let list = sight(&h, k).0.id;
        h.ctx().request_focus(list);
        if k.selectable {
            h.press(Key::Home);
        }
        settle(&mut h);
        h
    }

    /// A measured list in a scroll area, taller than it and with no scrolling of its own (its
    /// rows fit its height), and the same as a table: End, and Down past what's in sight, keep
    /// the keyboard row all in sight. (The area was asked to scroll by the rows' guessed
    /// heights and the row wasn't followed once they were measured: after End rows 23 to 31
    /// were in sight, with no active row, and Down left the new row partly cut off.)
    #[test]
    fn a_measured_list_that_cant_scroll_itself_keeps_the_keyboard_row_in_sight() {
        for table in [false, true] {
            let k = KeyCase { rows: 40, height: 2000.0, area: true, measured: true, selectable: true, table };
            let mut h = focused_case(k);
            h.press(Key::End);
            assert_eq!(h.state().1.cursor(), Some(39));
            keyboard_row_shown(&mut h, k, 39, "End");
            h.press(Key::Home);
            keyboard_row_shown(&mut h, k, 0, "Home");
            let below = sight(&h, k).1.iter().filter(|r| r.3).map(|r| r.0).max().unwrap() + 1;
            for c in 1..=below {
                h.press(Key::Down);
                keyboard_row_shown(&mut h, k, c, "Down");
            }
        }
    }

    /// A plain list taller than the scroll area it's in: the keys scroll the area, with no
    /// scrolling of its own (only End did) and with it (Home left row 0 above the area).
    #[test]
    fn the_keys_scroll_the_area_round_a_plain_list_taller_than_it() {
        let top = |h: &Harness<KeyState>, k: KeyCase| rows_seen(h, k)[0];
        // No scrolling of its own
        let k = KeyCase { rows: 50, height: 2000.0, area: true, measured: false, selectable: false, table: false };
        let mut h = focused_case(k);
        for _ in 0..30 {
            h.press(Key::Down);
        }
        settle(&mut h);
        assert_eq!(top(&h, k), 30, "Down scrolls a row at a time");
        h.press(Key::PageDown);
        settle(&mut h);
        assert!(top(&h, k) > 30, "Page Down scrolls on");
        h.press(Key::Home);
        settle(&mut h);
        assert_eq!(top(&h, k), 0, "Home goes to the top");
        // Scrolling itself as well
        let k = KeyCase { rows: 100_000, height: 2000.0, area: true, measured: false, selectable: false, table: false };
        let mut h = focused_case(k);
        h.press(Key::End);
        settle(&mut h);
        assert!(rows_seen(&h, k).contains(&99_999), "End goes to the end");
        h.press(Key::Home);
        settle(&mut h);
        assert_eq!(top(&h, k), 0, "Home goes to the top, the area scrolled up to it");
        h.press(Key::Down).press(Key::Down);
        settle(&mut h);
        h.press(Key::Up);
        settle(&mut h);
        assert_eq!(top(&h, k), 1, "Up goes back a row");
    }

    /// Page Down in a measured list that can't scroll itself, from a row near the bottom of
    /// what's in sight, passes only rows seen (it went by the rows' guessed heights below, from
    /// row 7 to row 21 where 9 rows were in sight, rows 16 to 20 never shown).
    #[test]
    fn a_page_in_a_list_that_cant_scroll_itself_passes_only_rows_seen() {
        for table in [false, true] {
            let k = KeyCase { rows: 40, height: 2000.0, area: true, measured: true, selectable: true, table };
            let mut h = focused_case(k);
            let n = sight(&h, k).1.iter().filter(|r| r.3).count();
            for _ in 0..n - 2 {
                h.press(Key::Down);
            }
            settle(&mut h);
            let (c, before) = (h.state().1.cursor().unwrap(), rows_seen(&h, k));
            h.press(Key::PageDown);
            settle(&mut h);
            let (to, after) = (h.state().1.cursor().unwrap(), rows_seen(&h, k));
            assert!(to > c && (c..=to).all(|r| before.contains(&r) || after.contains(&r)), "{k:?} from {c} to {to}: seen {before:?} then {after:?}");
            assert!(to - c >= n / 2, "{k:?} a page of the {n} rows in sight, from {c}: {to}");
            keyboard_row_shown(&mut h, k, to, "Page Down");
        }
    }

    /// Page Down in a measured list taller than the window, that nothing can scroll, from a row
    /// near the bottom of what's in sight: it goes no further than the rows drawn (it went by
    /// the guessed heights of rows below them, never seen), and the frames stop.
    #[test]
    fn a_page_in_a_list_nothing_can_scroll_goes_no_further_than_the_rows_drawn() {
        let k = KeyCase { rows: 40, height: 2000.0, area: false, measured: true, selectable: true, table: false };
        let mut h = focused_case(k);
        let n = sight(&h, k).1.iter().filter(|r| r.3).count();
        for _ in 0..n - 2 {
            h.press(Key::Down);
        }
        settle(&mut h);
        let (c, before) = (h.state().1.cursor().unwrap(), rows_seen(&h, k));
        h.press(Key::PageDown);
        settle(&mut h);
        let (to, after) = (h.state().1.cursor().unwrap(), rows_seen(&h, k));
        assert!(to > c && (c..=to).all(|r| before.contains(&r) || after.contains(&r)), "from {c} to {to}: seen {before:?} then {after:?}");
    }

    /// Every key, in each kind of list: in a scroll area that has to scroll for it (one that
    /// can't scroll itself, one that can but is taller than the area) or on its own, measured
    /// and not, choosing and plain, lists and tables. After each the frames stop, and the row
    /// the keyboard is on (a plain list's top row) is all in sight, drawn, and the active row.
    #[test]
    fn every_key_keeps_the_keyboard_row_in_sight_in_every_kind_of_list() {
        for (rows, height, area) in [(40, 2000.0, true), (100_000, 2000.0, true), (1000, 300.0, false)] {
            for measured in [false, true] {
                for selectable in [true, false] {
                    for table in [false, true] {
                        every_key(KeyCase { rows, height, area, measured, selectable, table });
                    }
                }
            }
        }
    }

    fn every_key(k: KeyCase) {
        let mut h = focused_case(k);
        let last = k.rows - 1;
        let down = rows_seen(&h, k).len() + 3;
        if k.selectable {
            let mut c = 0;
            let mut go = |h: &mut Harness<KeyState>, key: Key| {
                let before = rows_seen(h, k);
                h.press(key);
                settle(h);
                let to = h.state().1.cursor().unwrap_or_else(|| panic!("{k:?} {key:?} from {c}: no keyboard row"));
                match key {
                    Key::Down => assert_eq!(to, (c + 1).min(last), "{k:?} Down"),
                    Key::Up => assert_eq!(to, c.saturating_sub(1), "{k:?} Up"),
                    Key::Home => assert_eq!(to, 0, "{k:?} Home"),
                    Key::End => assert_eq!(to, last, "{k:?} End"),
                    _ => {
                        // A page passes only rows seen, before it or after
                        let after = rows_seen(h, k);
                        let passed = if to > c { c..=to } else { to..=c };
                        assert!(to != c, "{k:?} {key:?} from {c} didn't move");
                        assert!(passed.clone().all(|r| before.contains(&r) || after.contains(&r)), "{k:?} {key:?} from {c} to {to}: seen {before:?} then {after:?}");
                    }
                }
                keyboard_row_shown(h, k, to, &format!("{key:?} from {c}"));
                c = to;
            };
            for _ in 0..down {
                go(&mut h, Key::Down);
            }
            for key in [Key::PageDown, Key::PageDown, Key::Up, Key::Up, Key::PageUp, Key::End, Key::Up, Key::PageUp, Key::Home, Key::Down, Key::PageDown] {
                go(&mut h, key);
            }
        } else {
            // A plain list's keyboard row is the row at the top of what's in sight
            let go = |h: &mut Harness<KeyState>, key: Key| {
                let before = rows_seen(h, k);
                h.press(key);
                settle(h);
                let (list, rows) = sight(h, k);
                let after: Vec<usize> = rows.iter().filter(|r| r.2).map(|r| r.0).collect();
                let (t, to) = (before[0], after[0]);
                let what = format!("{k:?} {key:?} from {t}: seen {before:?} then {after:?}");
                match key {
                    Key::Down => assert_eq!(to, t + 1, "{what}"),
                    Key::Up => assert_eq!(to, t - 1, "{what}"),
                    Key::Home => assert_eq!(to, 0, "{what}"),
                    Key::End => assert!(after.contains(&last) && rows.iter().any(|r| r.0 == last && r.3), "{what}"),
                    Key::PageDown => assert!(to > t && to <= before[before.len() - 1] + 1, "{what}"),
                    _ => assert!(to < t && after[after.len() - 1] + 1 >= t, "{what}"),
                }
                if key != Key::End {
                    assert!(rows.iter().any(|r| r.0 == to && r.3), "{what}: row {to} isn't all in sight");
                }
                assert_eq!(list.active_descendant, None, "{what}");
            };
            for _ in 0..down {
                go(&mut h, Key::Down);
            }
            for key in [Key::PageDown, Key::PageDown, Key::Up, Key::Up, Key::PageUp, Key::End, Key::PageUp, Key::Home, Key::Down, Key::PageDown] {
                go(&mut h, key);
            }
        }
    }

    /// After a key, the frames settle, and row `c` of the list "Files" is drawn, all of it in
    /// sight (in the window and in every scroll area round it), and the list's active row.
    fn files_row_in_sight(h: &mut Harness<Selection>, c: usize, what: &str) {
        settle(h);
        assert_eq!(h.state().cursor(), Some(c), "{what}");
        let row = h.query(Role::ListBoxOption, &format!("Row {c}")).unwrap_or_else(|| panic!("{what}: row {c} isn't drawn"));
        let mut seen = Rect::from_min_size(vec2(0.0, 0.0), vec2(800.0, 600.0));
        for area in h.all(Role::ScrollView) {
            seen = seen.intersect(&area.rect);
        }
        assert!(row.rect.min.y >= seen.min.y - 0.5 && row.rect.max.y <= seen.max.y + 0.5, "{what}: row {c} at {:?} isn't all in sight in {seen:?}", row.rect);
        assert_eq!(h.get(Role::ListBox, "Files").active_descendant, Some(row.id), "{what}: row {c} isn't the active row");
    }

    /// A list in a scroll area partly scrolled out of the one round it: the keys keep the
    /// keyboard row in what can be seen of it, the inner area scrolling as far as it can and the
    /// outer one the rest. (The inner area scrolled by its own view's edges, past what could be
    /// seen of it, and the outer one never: Down from row 7 left the row cut off and then not
    /// drawn at all, and End left the last row out of sight.)
    #[test]
    fn a_list_in_an_area_partly_out_of_sight_keeps_the_keyboard_row_in_sight() {
        // (Taller than its rows, and as tall: End takes the inner area to its end, and the outer
        // one has to show the rest)
        for height in [2000.0, 1200.0] {
            let mut h = Harness::new_state(
                move |ui, sel: &mut Selection| {
                    ui.scroll_area("outer", 400.0, |ui| {
                        ui.allocate(vec2(10.0, 200.0));
                        ui.scroll_area("inner", 300.0, |ui| {
                            ui.virtual_list("files", ListOptions::new("Files", 50).height(height), sel, |ui, row| {
                                ui.label(&format!("Row {}", row.index));
                            });
                        });
                        ui.allocate(vec2(10.0, 600.0));
                    });
                },
                Selection::new(),
            );
            settle(&mut h);
            let id = h.get(Role::ListBox, "Files").id;
            h.ctx().request_focus(id);
            h.press(Key::Home);
            files_row_in_sight(&mut h, 0, "Home");
            for n in 1..20 {
                h.press(Key::Down);
                files_row_in_sight(&mut h, n, &format!("{height} Down"));
            }
            h.press(Key::End);
            files_row_in_sight(&mut h, 49, &format!("{height} End"));
            for n in (40..49).rev() {
                h.press(Key::Up);
                files_row_in_sight(&mut h, n, &format!("{height} Up"));
            }
            h.press(Key::Home);
            files_row_in_sight(&mut h, 0, &format!("{height} Home again"));
        }
    }

    /// A list in a scroll area taller than the window: the keys keep the keyboard row in the
    /// window. (The area scrolled by its own view's edges, below the window's: Down past the
    /// window's bottom left the row out of sight, not drawn.)
    #[test]
    fn a_list_in_an_area_taller_than_the_window_keeps_the_keyboard_row_in_sight() {
        let mut h = Harness::new_state(
            |ui, sel: &mut Selection| {
                ui.scroll_area("page", 1000.0, |ui| {
                    ui.virtual_list("files", ListOptions::new("Files", 50).height(2000.0), sel, |ui, row| {
                        ui.label(&format!("Row {}", row.index));
                    });
                });
            },
            Selection::new(),
        );
        settle(&mut h);
        let id = h.get(Role::ListBox, "Files").id;
        h.ctx().request_focus(id);
        h.press(Key::Home);
        files_row_in_sight(&mut h, 0, "Home");
        for n in 1..35 {
            h.press(Key::Down);
            files_row_in_sight(&mut h, n, "Down");
        }
        h.press(Key::End);
        files_row_in_sight(&mut h, 49, "End");
        h.press(Key::Home);
        files_row_in_sight(&mut h, 0, "Home again");
    }

    #[test]
    fn a_triple_click_on_a_row_activates_it_once() {
        // (A triple click was two double clicks: the row was opened twice)
        let mut h = Harness::new_state(
            |ui, n: &mut u32| {
                let mut sel = Selection::new();
                let r = ui.virtual_list("files", ListOptions::new("Files", 5).height(240.0), &mut sel, |ui, row| {
                    ui.label(&format!("Row {}", row.index));
                });
                *n += r.activated.is_some() as u32;
            },
            0u32,
        );
        let p = h.get(Role::ListBoxOption, "Row 2").rect.center();
        h.click_at(p).click_at(p).click_at(p);
        assert_eq!(*h.state(), 1);
    }

    /// A list in a dialog, whose clip is everything: as tall as the window lets it be (not a
    /// hundred thousand points), drawing only the rows in the window, and End shows the last.
    #[test]
    fn a_list_filling_a_dialog_is_no_taller_than_the_window() {
        for measured in [false, true] {
            let mut h = Harness::new_state(
                move |ui, s: &mut (Selection, usize)| {
                    let mut open = true;
                    ui.dialog(&mut open, "D", |ui| {
                        let mut o = ListOptions::new("Files", 100_000);
                        if measured {
                            o = o.measured();
                        }
                        ui.virtual_list("files", o, &mut s.0, |ui, row| {
                            s.1 += 1;
                            ui.label(&format!("Row {}", row.index));
                        });
                    });
                },
                (Selection::new(), 0usize),
            );
            settle(&mut h);
            h.state_mut().1 = 0;
            h.step();
            let window = Rect::from_min_size(vec2(0.0, 0.0), vec2(800.0, 600.0));
            let list = h.get(Role::ListBox, "Files");
            assert!(list.rect.max.y <= window.max.y + 0.5, "measured {measured}: in the window, not {:?}", list.rect);
            assert!(h.state().1 < 100, "measured {measured}: only the rows in the window drawn, not {}", h.state().1);
            h.ctx().request_focus(list.id);
            h.press(Key::End);
            settle(&mut h);
            let last = h.get(Role::ListBoxOption, "Row 99999").rect;
            assert!(last.max.y <= window.max.y + 0.5, "measured {measured}: the last row in sight, not at {last:?}");
        }
    }

    /// A list taller than the window in a dialog (nothing round it to scroll it): the keys
    /// scroll the list itself to keep the keyboard row in the window.
    #[test]
    fn a_list_taller_than_the_window_in_a_dialog_scrolls_itself() {
        for measured in [false, true] {
            let mut h = Harness::new_state(
                move |ui, s: &mut Selection| {
                    let mut open = true;
                    ui.dialog(&mut open, "D", |ui| {
                        let mut o = ListOptions::new("Files", 100_000).height(2000.0);
                        if measured {
                            o = o.measured();
                        }
                        ui.virtual_list("files", o, s, |ui, row| {
                            ui.label(&format!("Row {}", row.index));
                        });
                    });
                },
                Selection::new(),
            );
            settle(&mut h);
            let id = h.get(Role::ListBox, "Files").id;
            h.ctx().request_focus(id);
            h.press(Key::Home);
            settle(&mut h);
            for _ in 0..40 {
                h.press(Key::Down);
            }
            settle(&mut h);
            assert_eq!(h.state().cursor(), Some(40));
            let row = h.get(Role::ListBoxOption, "Row 40").rect;
            assert!(row.min.y >= 0.0 && row.max.y <= 600.5, "measured {measured}: the keyboard row in the window, not at {row:?}");
        }
    }

    /// The index of the first row all in sight of the scroll area (in the window).
    fn first_in_area(h: &Harness<Selection>) -> usize {
        let area = h.all(Role::ScrollView)[0].rect;
        h.all(Role::ListBoxOption)
            .into_iter()
            .filter(|n| n.rect.min.y >= area.min.y - 0.5 && n.rect.max.y <= area.max.y + 0.5)
            .filter_map(|n| n.label.split(' ').nth(1).and_then(|i| i.parse().ok()))
            .min()
            .expect("a row in sight")
    }

    /// A measured list taller than the scroll area round it, which can't scroll itself: the
    /// wheel over it soon after End scrolls the area, and the list doesn't take it back to
    /// the last row.
    #[test]
    fn the_wheel_after_end_isnt_undone_by_a_list_following_its_row() {
        for wait in [0usize, 1, 2, 3] {
            let mut h = wheel_case();
            settle(&mut h);
            let id = h.get(Role::ListBox, "Files").id;
            h.ctx().request_focus(id);
            h.press(Key::Home);
            settle(&mut h);
            let p = h.get(Role::ScrollView, "").rect.center();
            h.run(crate::input::UiInput { events: vec![InputEvent::Key(Key::End)], ..Default::default() });
            for _ in 0..wait {
                h.step();
            }
            h.run(crate::input::UiInput { pointer: Some(p), wheel: vec2(0.0, 300.0), ..Default::default() });
            h.hover_at(vec2(400.0, 550.0));
            settle(&mut h);
            let wheeled = first_in_area(&h);
            // (Where End leaves it, settled)
            h.press(Key::End);
            settle(&mut h);
            let end = first_in_area(&h);
            assert!(wheeled + 3 <= end, "wait {wait}: row {wheeled} first after the wheel, where End leaves row {end}");
        }
    }

    /// As the wheel, the scroll area's scrollbar dragged soon after End: the list doesn't take
    /// it back to the last row.
    #[test]
    fn the_scrollbar_dragged_after_end_isnt_undone_by_a_list_following_its_row() {
        for wait in [0usize, 1, 2, 3] {
            let mut h = wheel_case();
            settle(&mut h);
            let id = h.get(Role::ListBox, "Files").id;
            h.ctx().request_focus(id);
            h.press(Key::Home);
            settle(&mut h);
            h.run(crate::input::UiInput { events: vec![InputEvent::Key(Key::End)], ..Default::default() });
            for _ in 0..wait {
                h.step();
            }
            // The thumb, where the area is scrolled to (its 400 points over the list's 3000)
            let area = h.all(Role::ScrollView)[0].rect;
            let scrolled = area.min.y - h.get(Role::ListBox, "Files").rect.min.y;
            let thumb = vec2(area.max.x - 3.0, area.min.y + (scrolled + 200.0) / 3000.0 * 400.0);
            h.drag_at(thumb, thumb - vec2(0.0, 100.0), 4);
            h.hover_at(vec2(400.0, 550.0));
            settle(&mut h);
            let dragged = first_in_area(&h);
            h.ctx().request_focus(id);
            h.press(Key::End);
            settle(&mut h);
            let end = first_in_area(&h);
            assert!(dragged + 3 <= end, "wait {wait}: row {dragged} first after the drag, where End leaves row {end}");
        }
    }

    /// A measured list 3000 points tall in a scroll area 400 tall: its rows take less than its
    /// height, so it can't scroll itself, and the area scrolls it.
    fn wheel_case() -> Harness<'static, Selection> {
        Harness::new_state(
            |ui, sel: &mut Selection| {
                ui.scroll_area("page", 400.0, |ui| {
                    ui.virtual_list("files", ListOptions::new("Files", 60).height(3000.0).measured(), sel, |ui, row| {
                        ui.label(&format!("Row {}", row.index));
                        ui.label("and a second line");
                    });
                });
            },
            Selection::new(),
        )
    }

    // (2026-12-03: each row's UI took an id from the list's UI, so every widget after the list
    // got another id whenever the rows drawn changed, and focus and typing went elsewhere)
    #[test]
    fn widgets_after_a_list_keep_their_ids_however_many_rows_are_drawn() {
        let mut h = Harness::new_state(
            |ui, s: &mut (Selection, String, String)| {
                ui.virtual_list("l", ListOptions::new("Rows", 60).height(120.0), &mut s.0, |ui, row| {
                    ui.label(&format!("Row {}", row.index));
                });
                ui.text_edit(&mut s.1, "P");
                ui.text_edit(&mut s.2, "Q");
                ui.button("After");
            },
            (Selection::new(), "p".to_string(), "q".to_string()),
        );
        let rows = |h: &Harness<(Selection, String, String)>| h.all(Role::ListBoxOption).len();
        let after = h.get(Role::Button, "After").id;
        let q = h.tree().iter().find(|n| n.value.as_deref() == Some("q")).unwrap().rect.center();
        h.click_at(q).type_text("1");
        let drawn = rows(&h);
        // (Half a row: one more row drawn)
        let list = h.get(Role::ListBox, "Rows").rect.center();
        h.scroll_at(list, vec2(0.0, -12.0));
        assert_ne!(rows(&h), drawn, "another number of rows drawn");
        assert_eq!(h.get(Role::Button, "After").id, after, "the same id at another offset");
        h.type_text("2");
        assert_eq!((h.state().1.as_str(), h.state().2.as_str()), ("p", "12"), "typing stays in the field that has focus (its focusing click chose all of it)");
    }

    // (2026-12-03: a wheel turn and a key given before a frame shared it, and the list took the
    // key first: Home, then the wheel, left it scrolled down)
    #[test]
    fn a_wheel_turn_then_a_key_before_a_frame_act_in_that_order() {
        let mut h = Harness::new_state(
            |ui, s: &mut State| {
                // (Room above it: the rows scrolled off its top are still in the window)
                ui.add_space(60.0);
                ui.virtual_list("files", ListOptions::new("Files", 60).height(120.0), &mut s.sel, |ui, row| {
                    ui.label(&format!("Row {}", row.index));
                });
                ui.button("After");
            },
            State { sel: Selection::new(), drawn: 0, activated: None, menu: None },
        );
        let row1 = h.get(Role::ListBoxOption, "Row 1").rect.center();
        h.click_at(row1);
        assert_eq!(chosen(&h), vec![1]);
        h.run(crate::input::UiInput { pointer: Some(row1), wheel: vec2(0.0, -40.0), events: vec![InputEvent::Key(Key::Home)], ..Default::default() });
        h.step();
        assert_eq!(chosen(&h), vec![0], "Home");
        h.click_at(row1);
        assert_eq!(chosen(&h), vec![1], "the row clicked is the one there before");
    }
}
