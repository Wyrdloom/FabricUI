//! Tab bars: tabs that wrap onto more rows when they don't fit, chosen with the mouse or the
//! arrow keys, dragged into another order, and closed.

use crate::access::Role;
use crate::context::{CursorIcon, Id};
use crate::geom::{Rect, Vec2, vec2};
use crate::input::{InputEvent, Key, Modifiers};
use crate::ui::{Response, Sense, Ui};
use std::hash::Hash;

/// What a tab bar lets the user do besides choosing a tab.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct TabBarOptions {
    /// Tabs are dragged into another order (or moved with Ctrl+Shift+Left and Right).
    pub reorderable: bool,
    /// Each tab has a close button (and Delete closes the focused tab).
    pub closable: bool,
    /// A toggle at the row's end switches the tabs between their names and icons (two letters of each name, the name
    /// its tooltip), as Web UI's tabs have ("Show tabs as icons" / "Show tab names").
    pub views: bool,
    /// The first this many tabs stay: none has a close button, and none moves or has another moved before it (a
    /// fixed first tab, such as a Guide beside the chats).
    pub pinned: usize,
}

thread_local! {
    /// Web UI's compress and expand icons (cdn/icons), the names/icons toggle's, as Web UI's tabs draw it.
    static VIEW_ICONS: [Option<super::Icon>; 2] = [
        super::Icon::from_webui(include_str!("webui_icons/compress.webui")).ok(),
        super::Icon::from_webui(include_str!("webui_icons/expand.webui")).ok(),
    ];
}

/// Whether a tab bar shows its tabs as icons (`TabBarOptions::views`).
#[derive(Default)]
struct TabView {
    icons: bool,
}

/// What happened to a tab bar this frame. Moves and closes are only asked for: the app makes
/// them, with `apply` or its own way.
#[derive(Clone, Debug, Default)]
pub struct TabBarResponse {
    /// The tabs as one widget.
    pub response: Response,
    /// Each tab's own response, in the bar's order (for a tab's context menu or tooltip).
    pub tabs: Vec<Response>,
    /// Another tab was chosen.
    pub changed: bool,
    /// A tab was moved, from the first place to the second (each counted in the order as it
    /// is: before the move, and after it).
    pub moved: Option<(usize, usize)>,
    /// A tab's close button was pressed (counted in the order after `moved`, when both are
    /// asked for in one frame).
    pub closed: Option<usize>,
    /// A tab being dragged, and where the pointer is: off the bar, the app may show where it
    /// would go (another pane, a split).
    pub dragging: Option<(usize, Vec2)>,
    /// A tab dragged off the bar and let go there, and where: the app's to place (no move in
    /// the bar is asked for).
    pub dropped: Option<(usize, Vec2)>,
}

impl TabBarResponse {
    /// Makes the move or close asked for in `items` (the app's tabs, in the bar's order), and
    /// moves `selected` to stay on the tab it was on (or the one taking its place).
    pub fn apply<T>(&self, items: &mut Vec<T>, selected: &mut usize) {
        if let Some((from, to)) = self.moved
            && from < items.len() && to < items.len() {
                let item = items.remove(from);
                items.insert(to, item);
                *selected = after_move(*selected, from, to);
            }
        if let Some(i) = self.closed
            && i < items.len() {
                items.remove(i);
                if i < *selected {
                    *selected -= 1;
                }
                *selected = (*selected).min(items.len().saturating_sub(1));
            }
    }
}

/// A tab being dragged, kept between frames.
#[derive(Default, Clone)]
struct TabDrag {
    /// The tab held, its name, and whether it has moved far enough to be a drag.
    held: Option<usize>,
    name: String,
    dragging: bool,
}

impl TabDrag {
    /// The tab held, followed by its name when the app has added, moved or closed tabs since
    /// (the nearest of that name, when several have it). Its tab gone, the drag ends: it never
    /// moves the tab that came to its place.
    fn follow(&mut self, names: &[&str]) {
        let Some(i) = self.held else { return };
        if names.get(i) == Some(&self.name.as_str()) {
            return;
        }
        let found = names.iter().enumerate().filter(|(_, n)| **n == self.name).map(|(k, _)| k).min_by_key(|k| k.abs_diff(i));
        match found {
            Some(k) => self.held = Some(k),
            None => *self = TabDrag::default(),
        }
    }
}

/// Where the tab at `i` is after the tab at `from` moves to `to`.
fn after_move(i: usize, from: usize, to: usize) -> usize {
    if i == from {
        to
    } else if from < i && i <= to {
        i - 1
    } else if to <= i && i < from {
        i + 1
    } else {
        i
    }
}

/// The tab with keyboard focus, kept between frames by its place and name: tabs' ids are their
/// places, so when the app moves or closes tabs, focus follows the tab it was on.
#[derive(Default, Clone)]
struct TabFocus {
    slot: Option<usize>,
    name: String,
    /// The move and close asked for that frame (the app most likely made them).
    moved: Option<(usize, usize)>,
    closed: Option<usize>,
}

/// Where focus goes, among `names`, from the tab that was at `k` named `name` (`moved` and
/// `closed` asked for since): to that tab where it is now, to the tab in its place when it was
/// closed, or nowhere new when the app made no change.
fn focus_after(names: &[&str], k: usize, name: &str, moved: Option<(usize, usize)>, closed: Option<usize>) -> usize {
    let n = names.len();
    let at = |i: usize| names.get(i).is_some_and(|s| *s == name);
    let moved_to = moved.map_or(k, |(from, to)| after_move(k, from, to));
    let shut = closed == Some(moved_to);
    let p = match closed {
        Some(c) if c < moved_to => moved_to - 1,
        _ => moved_to,
    };
    if !shut && at(p) {
        p
    } else if at(k) {
        k
    } else if shut {
        p.min(n.saturating_sub(1))
    } else {
        // (The app changed its tabs its own way: the nearest of that name, or the tab in its place)
        (0..n).filter(|&i| at(i)).min_by_key(|&i| i.abs_diff(k)).unwrap_or(k.min(n.saturating_sub(1)))
    }
}

/// Where a tab dropped at `p` goes: the place among `rects` (0 to their count) whose edge is
/// nearest, rows counting more than columns.
fn drop_slot(rects: &[Rect], p: Vec2) -> usize {
    let mut best = (f32::INFINITY, 0);
    for (k, r) in rects.iter().enumerate() {
        for (x, slot) in [(r.min.x, k), (r.max.x, k + 1)] {
            let (dx, dy) = (p.x - x, (p.y - r.center().y) * 3.0);
            let d = dx * dx + dy * dy;
            if d < best.0 {
                best = (d, slot);
            }
        }
    }
    best.1
}

impl Ui<'_> {
    /// A bar of tabs named `names`, `selected` the one chosen, wrapping onto more rows when they
    /// don't fit the width. A tab is chosen by clicking it, or with Left, Right, Home and End
    /// while one has focus (the bar is one stop in the Tab order: its chosen tab). With
    /// `options` tabs can be dragged into another order and closed; the response says which,
    /// and the app changes its tabs to match (`TabBarResponse::apply`). Ids come from
    /// `id_source`.
    pub fn tab_bar(&mut self, id_source: impl Hash, selected: &mut usize, names: &[&str], options: TabBarOptions) -> TabBarResponse {
        let id = self.make_id(("tab_bar", id_source));
        self.tab_bar_with_id(id, selected, names, options)
    }

    /// A `tab_bar` whose tabs with `marked` true carry a dot after their names, as an editor
    /// marks a file with unsaved changes ("Unsaved changes" to a screen reader). A tab beyond
    /// `marked`'s end isn't marked.
    pub fn tab_bar_marked(&mut self, id_source: impl Hash, selected: &mut usize, names: &[&str], marked: &[bool], options: TabBarOptions) -> TabBarResponse {
        let id = self.make_id(("tab_bar", id_source));
        self.tab_bar_marked_with_id(id, selected, names, marked, options)
    }

    pub(crate) fn tab_bar_with_id(&mut self, id: Id, selected: &mut usize, names: &[&str], options: TabBarOptions) -> TabBarResponse {
        self.tab_bar_marked_with_id(id, selected, names, &[], options)
    }

    fn tab_bar_marked_with_id(&mut self, id: Id, selected: &mut usize, names: &[&str], marked: &[bool], options: TabBarOptions) -> TabBarResponse {
        let theme = self.theme().clone();
        let n = names.len();
        let mut out = TabBarResponse::default();
        let start = self.cursor();
        let w = self.available_width().max(1.0);
        let (pad, h, gap) = (theme.button_padding, theme.row_height, 2.0);
        let close_w_any = if options.closable { h * 0.7 } else { 0.0 };
        let pinned = options.pinned.min(n);
        let close_of = |i: usize| if i < pinned { 0.0 } else { close_w_any };
        let is_marked = |i: usize| marked.get(i).copied().unwrap_or(false);
        // (A marked tab's dot, between its name and its close button)
        let dot_w = (h * 0.4).round();
        let icons = options.views && self.ctx.state::<TabView>(id.with("view")).icons;
        // (The names/icons toggle keeps its room at the first row's end)
        let toggle_w = if options.views { h } else { 0.0 };
        let full_w = w;
        let w = if options.views { (w - toggle_w - gap).max(1.0) } else { w };
        // What each tab shows: its name, or as an icon two letters of it
        let shown: Vec<String> = names.iter().map(|name| if icons { super::tile_select::initials(name) } else { name.to_string() }).collect();

        // Each tab's place, onto a new row when the row is full
        let galleys: Vec<_> = shown.iter().map(|t| self.layout_text(t, theme.text_size, None)).collect();
        let mut rects = Vec::with_capacity(n);
        let (mut x, mut y) = (start.x, start.y);
        for (i, g) in galleys.iter().enumerate() {
            let mark_w = if is_marked(i) { dot_w } else { 0.0 };
            let tw = (g.size.x + pad.x * 2.0 + close_of(i) + mark_w).min(w);
            if x > start.x && x + tw > start.x + w {
                x = start.x;
                y += h + gap;
            }
            rects.push(Rect::from_min_size(vec2(x, y), vec2(tw, h)));
            x += tw + gap;
        }
        let bar = Rect::from_min_max(start, vec2(start.x + w, if n == 0 { start.y } else { y + h }));
        let list = id;
        self.access_node(list, bar, Role::TabList, "");
        let tab_id = |i: usize| id.with(("tab", i));
        let mut drag = self.ctx.state::<TabDrag>(id).clone();
        drag.follow(names);
        // Focus follows its tab when the app moved or closed tabs since last frame
        let focus_id = id.with("focus");
        let kept = std::mem::take(self.ctx.state::<TabFocus>(focus_id));
        if let Some(k) = kept.slot.filter(|&k| self.ctx.memory.focus == Some(tab_id(k))) {
            if n == 0 {
                // The last tab went: focus is on the bar, where it was (never on nothing), a Tab
                // stop while it has it, so Tab goes on from there
                self.ctx.memory.set_focus(Some(id));
            } else {
                let to = focus_after(names, k, &kept.name, kept.moved, kept.closed);
                if to != k {
                    self.ctx.memory.set_focus(Some(tab_id(to)));
                }
            }
        }
        // (Placed once focus is moved to it above, so a Tab this frame goes on from it)
        if n == 0 && self.ctx.memory.focus == Some(id) {
            self.tab_stop(id, bar);
        }
        // (On the empty bar when a tab came: the chosen tab)
        if n > 0 && self.ctx.memory.focus == Some(id) {
            self.ctx.memory.set_focus(Some(tab_id(if *selected < n { *selected } else { 0 })));
        }
        let held_down = self.ctx.input.primary.down;
        let released = self.ctx.input.primary.released;

        // From the keyboard, for the focused tab, each key in the order pressed (so two in one
        // frame both count, a tab drawn already or not): Left and Right choose the tab beside
        // it, Home and End the first and last; Ctrl+Shift moves it; Delete closes it. One move
        // and one close a frame (the app makes them before the next): the bar's keys after
        // them do nothing. Not while disabled, nor behind a dialog or out of sight.
        let focused = (0..n).find(|&k| self.ctx.memory.focus == Some(tab_id(k)));
        if let Some(mut k) = focused.filter(|&k| self.keys_reach(rects[k])) {
            let m = self.modifiers();
            let moving = options.reorderable && m.matches(Modifiers::COMMAND_SHIFT);
            // (With Alt, Ctrl or Command, other than moving a tab, the app's shortcuts)
            let plain = !(m.command || m.ctrl || m.alt);
            let bar_key = |e: &InputEvent| match e {
                InputEvent::Key(Key::Left | Key::Right | Key::Home | Key::End) => plain || moving,
                InputEvent::Key(Key::Delete) => options.closable,
                _ => false,
            };
            while let Some(InputEvent::Key(key)) = self.take_event(bar_key) {
                if out.closed.is_some() {
                    continue;
                }
                if key == Key::Delete {
                    // (The tab moved, if it was: counted in the order after the move, below; a pinned one stays)
                    out.closed = (k >= pinned).then_some(k);
                    continue;
                }
                if out.moved.is_some() {
                    continue;
                }
                if moving && matches!(key, Key::Left | Key::Right) {
                    // (Focus moves with the tab next frame, once the app has moved it)
                    let to = if key == Key::Right { (k + 1 < n).then_some(k + 1) } else { k.checked_sub(1) };
                    let to = to.filter(|t| k >= pinned && *t >= pinned);
                    out.moved = to.map(|t| (k, t));
                    continue;
                }
                let t = match key {
                    Key::Right => (k + 1) % n,
                    Key::Left => (k + n - 1) % n,
                    Key::Home => 0,
                    _ => n - 1,
                };
                if *selected != t {
                    *selected = t;
                    out.changed = true;
                }
                self.ctx.memory.set_focus(Some(tab_id(t)));
                k = t;
            }
        }

        // The bar's one Tab stop: the tab focused (so Tab goes on from it, after the keys above
        // moved it), else the one chosen
        let focused = (0..n).find(|&k| self.ctx.memory.focus == Some(tab_id(k)));
        let tab_stop = focused.unwrap_or(if *selected < n { *selected } else { 0 });

        for (i, name) in names.iter().enumerate() {
            let rect = rects[i];
            let tid = tab_id(i);
            let close_w = close_of(i);
            self.with_access_parent(list, |ui| {
                ui.access_node(tid, rect, Role::Tab, name);
            });

            // Its close button first, so it wins the pointer over the tab (drawn over the tab's
            // background below)
            let close = (options.closable && i >= pinned).then(|| {
                let c = Rect::from_min_size(vec2(rect.max.x - close_w, rect.min.y), vec2(close_w, h));
                let cr = self.interact(c.expand(-3.0), tid.with("close"), Sense::CLICK_NO_TAB);
                if cr.clicked {
                    out.closed = Some(i);
                }
                if cr.hovered {
                    self.set_cursor_icon(CursorIcon::PointingHand);
                }
                let label = format!("Close {name}");
                self.with_access_parent(tid, |ui| {
                    ui.access(&cr, Role::Button, &label);
                });
                (c, cr)
            });

            let movable = options.reorderable && i >= pinned;
            let sense = Sense { click: true, drag: movable, focusable: false, tab: i == tab_stop };
            let mut r = self.interact(rect, tid, sense);

            if r.pressed {
                // (Focus without its ring, so the arrows work after a click)
                self.ctx.request_focus(tid);
            }
            // Dragged: held, then moved far enough (in the frame it's let go too, which then
            // isn't a click that chooses it: `press_dragged`)
            if movable && r.pressed {
                drag = TabDrag { held: Some(i), name: name.to_string(), dragging: false };
            }
            if drag.held == Some(i) && self.press_dragged(&mut r) {
                drag.dragging = true;
            }
            if r.clicked && *selected != i {
                *selected = i;
                out.changed = true;
            }

            let on_now = *selected == i;
            // As Web UI's tabs: each in the tabs' colour, the one shown in the active colour
            let style = if on_now { theme.tab_on } else { theme.tab };
            let v = if r.hovered && !on_now { style.hovered } else { style.idle };
            let (bg, text) = (v.bg, v.text);
            self.paint_rect(rect, bg, theme.radius);
            // (The title ends with "…" before the dot and the close button, when it's too wide)
            let mark_w = if is_marked(i) { dot_w } else { 0.0 };
            let room = rect.width() - close_w - mark_w - pad.x * 2.0;
            let fitted = if galleys[i].size.x > room + 0.5 { Some(self.layout_text_fitted(&shown[i], theme.text_size, room).0) } else { None };
            let cut = fitted.is_some();
            let g = fitted.as_ref().unwrap_or(&galleys[i]);
            let saved = self.clip;
            self.clip = self.clip.intersect(&Rect::from_min_max(rect.min, vec2(rect.max.x - close_w, rect.max.y)));
            self.paint_galley(vec2(rect.min.x + pad.x, rect.center().y - g.size.y * 0.5), g, text);
            if mark_w > 0.0 {
                let d = (dot_w * 0.5).round();
                let c = vec2(rect.min.x + pad.x + g.size.x + mark_w * 0.5, rect.center().y);
                self.paint_rect(Rect::from_min_size(c - vec2(d, d) * 0.5, vec2(d, d)), text, d * 0.5);
            }
            self.clip = saved;
            if let Some((c, cr)) = close {
                if cr.hovered {
                    self.paint_rect(c.expand(-3.0), theme.button.hovered.bg, theme.radius);
                }
                let s = close_w * 0.18;
                let m = c.center();
                let col = if cr.hovered { theme.strong_text } else { theme.weak_text };
                // A cross: two thin bars from corner to corner
                for d in [1.0, -1.0] {
                    let (a, b) = (vec2(m.x - s, m.y - s * d), vec2(m.x + s, m.y + s * d));
                    let t = vec2(0.7, 0.7 * d);
                    self.paint_corners([a - vec2(t.y, -t.x), b - vec2(t.y, -t.x), b + vec2(t.y, -t.x), a + vec2(t.y, -t.x)], col);
                }
            }
            if r.hovered && !drag.dragging {
                self.set_cursor_icon(CursorIcon::PointingHand);
            }
            r.changed = out.changed && on_now;
            self.with_access_parent(list, |ui| {
                let node = ui.access(&r, Role::Tab, name);
                node.selected = Some(on_now);
                node.position = Some((i as u32 + 1, n as u32));
                node.rect = rect;
                // (As an icon, or cut short, its whole name is its tooltip; a marked tab says so)
                let unsaved = is_marked(i).then_some("Unsaved changes");
                if icons || cut {
                    let tip = match unsaved {
                        Some(u) => format!("{name} ({})", u.to_lowercase()),
                        None => name.to_string(),
                    };
                    ui.tooltip(&r, &tip);
                } else if let Some(u) = unsaved {
                    node.description = Some(u.to_string());
                }
            });
            out.tabs.push(r);
            out.response = if i == 0 { r } else { out.response.union(r) };
        }

        // (A drag of a tab that's gone, in a bar no longer reordered, now disabled, or behind a
        // modal dialog opened meanwhile, ends)
        if drag.held.is_some_and(|from| from >= n) || !options.reorderable || !self.takes_keys() {
            drag = TabDrag::default();
        }
        // A drag: a marker where the tab would go, and the move asked for when it's let go (with
        // no pointer, one that left the window or a release made up as the window lost focus,
        // there's nowhere it would go: no marker, and let go there, no move)
        if let (Some(from), true, Some(p)) = (drag.held, drag.dragging, self.pointer()) {
            // (Off the bar, the app places it: another pane, a split)
            let bar = rects.iter().skip(1).fold(rects[0], |a, r| a.union(r)).expand(h * 0.5);
            let off = !bar.contains(p);
            if held_down {
                out.dragging = Some((from, p));
            }
            if off && released {
                out.dropped = Some((from, p));
            }
            let slot = drop_slot(&rects, p).max(pinned);
            if held_down && !off {
                self.set_cursor_icon(CursorIcon::Grabbing);
                let r = if slot < n { rects[slot] } else { rects[n - 1] };
                let x = if slot < n { r.min.x - gap * 0.5 } else { r.max.x + gap * 0.5 };
                self.paint_rect_on_top(Rect::from_min_size(vec2(x - 1.0, r.min.y), vec2(2.0, h)), theme.accent, 0.0);
            }
            if released && !off {
                let to = if slot > from { slot - 1 } else { slot };
                if to != from && from < n {
                    out.moved = Some((from, to.min(n - 1)));
                }
            }
        }
        if !held_down {
            drag = TabDrag::default();
        }
        *self.ctx.state::<TabDrag>(id) = drag;
        // A close asked for with a move counts in the order after it, as `apply` makes them
        if let (Some(c), Some((from, to))) = (out.closed, out.moved) {
            out.closed = Some(after_move(c, from, to));
        }
        let focus = self.ctx.memory.focus;
        if let Some(k) = (0..n).find(|&k| focus == Some(tab_id(k))) {
            *self.ctx.state::<TabFocus>(focus_id) = TabFocus { slot: Some(k), name: names[k].to_string(), moved: out.moved, closed: out.closed };
        }
        // The names/icons toggle, at the first row's end: inward arrows to show icons, outward to show names
        if options.views && n > 0 {
            let toggle = Rect::from_min_size(vec2(start.x + full_w - toggle_w, start.y), vec2(toggle_w, h));
            let tr = self.interact(toggle, id.with("view-toggle"), Sense::CLICK);
            if tr.clicked {
                let view = self.ctx.state::<TabView>(id.with("view"));
                view.icons = !view.icons;
            }
            let now = self.ctx.state::<TabView>(id.with("view")).icons;
            let label = if now { "Show tab names" } else { "Show tabs as icons" };
            let color = if tr.hovered { theme.strong_text } else { theme.text };
            if tr.hovered {
                self.paint_rect(toggle, theme.button.hovered.bg, theme.radius);
            }
            // Web UI's own icons for it: compress to show icons, expand to show names
            let side = (h * 0.6).round();
            let icon_rect = Rect::from_min_size(toggle.center() - vec2(side, side) * 0.5, vec2(side, side));
            VIEW_ICONS.with(|icons| {
                if let Some(icon) = &icons[usize::from(now)] {
                    self.paint_icon(icon, icon_rect, color);
                }
            });
            self.with_access_parent(list, |ui| {
                ui.access(&tr, Role::ToggleButton, label).selected = Some(now);
            });
            self.tooltip(&tr, label);
        }
        if n > 0 {
            self.allocate(vec2(full_w.min(bar.width() + toggle_w + gap), bar.height()));
        }
        out.response.changed = out.changed;
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::Harness;

    #[test]
    fn tabs_switch_between_their_names_and_icons_with_the_toggle_at_the_rows_end() {
        let mut h = Harness::new(|ui| {
            let mut at = 0;
            ui.tabs(&mut at, &["Commit", "Branches", "Ignore"]);
        });
        h.set_size(vec2(600.0, 200.0)).step();
        let named = h.get(Role::Tab, "Branches").rect;
        let toggle = h.get(Role::ToggleButton, "Show tabs as icons");
        assert_eq!(toggle.selected, Some(false));
        assert!(toggle.rect.max.x > 590.0, "at the row's end: {:?}", toggle.rect);
        h.click(Role::ToggleButton, "Show tabs as icons").step();
        // As icons: narrower, each still named for a screen reader, with its name as its tooltip
        let icon = h.get(Role::Tab, "Branches");
        assert!(icon.rect.width() < named.width(), "{:?} {named:?}", icon.rect);
        assert_eq!(icon.description.as_deref(), Some("Branches"));
        h.click(Role::ToggleButton, "Show tab names").step();
        assert_eq!(h.get(Role::Tab, "Branches").rect.width(), named.width());
        // Drawn with Web UI's compress and expand icons, as every other such toggle is
        assert!(VIEW_ICONS.with(|icons| icons.iter().all(Option::is_some)));
    }
    use crate::paint::{Quad, kind};

    struct Tabs {
        names: Vec<String>,
        selected: usize,
        moved: Option<(usize, usize)>,
    }

    fn tabs(n: usize, options: TabBarOptions) -> Harness<'static, Tabs> {
        Harness::new_state(
            move |ui, s: &mut Tabs| {
                ui.button("Before");
                let names: Vec<&str> = s.names.iter().map(|n| n.as_str()).collect();
                let r = ui.tab_bar("files", &mut s.selected, &names, options);
                s.moved = s.moved.or(r.moved);
                r.apply(&mut s.names, &mut s.selected);
                ui.button("After");
            },
            Tabs { names: (0..n).map(|i| format!("file{i}.rs")).collect(), selected: 0, moved: None },
        )
    }

    fn order(h: &Harness<Tabs>) -> Vec<String> {
        h.all(Role::Tab).into_iter().map(|t| t.label).collect()
    }

    #[test]
    fn tabs_that_dont_fit_wrap_and_can_all_be_reached() {
        let mut h = tabs(14, TabBarOptions::default());
        h.set_size(vec2(260.0, 400.0));
        let all = h.all(Role::Tab);
        assert_eq!(all.len(), 14);
        assert!(all.iter().all(|t| !t.offscreen));
        h.click(Role::Tab, "file13.rs");
        assert_eq!(h.state().selected, 13);
        assert_eq!(h.get(Role::Tab, "file13.rs").position, Some((14, 14)));
        assert_eq!(h.get(Role::Tab, "file13.rs").selected, Some(true));
    }

    #[test]
    fn the_bar_is_one_tab_stop_and_the_arrows_choose() {
        let mut h = tabs(4, TabBarOptions::default());
        h.click(Role::Tab, "file2.rs");
        h.press(Key::Tab);
        assert_eq!(h.focused().map(|n| n.label), Some("After".into()), "only the chosen tab is a stop");
        h.hold(Modifiers::SHIFT).press(Key::Tab).hold(Modifiers::NONE);
        assert_eq!(h.focused().map(|n| n.label), Some("file2.rs".into()));
        h.press(Key::Right);
        assert_eq!(h.state().selected, 3);
        assert_eq!(h.focused().map(|n| n.label), Some("file3.rs".into()), "focus follows");
        h.press(Key::Right);
        assert_eq!(h.state().selected, 0, "round to the first");
        h.press(Key::End);
        assert_eq!(h.state().selected, 3);
        h.press(Key::Home).press(Key::Left);
        assert_eq!(h.state().selected, 3);
    }

    #[test]
    fn a_tab_dragged_past_others_is_moved_there() {
        let mut h = tabs(4, TabBarOptions { reorderable: true, closable: false, ..Default::default() });
        let from = h.get(Role::Tab, "file0.rs").rect.center();
        let past = h.get(Role::Tab, "file2.rs").rect;
        h.drag_at(from, vec2(past.max.x - 2.0, past.center().y), 8);
        assert_eq!(h.state().moved, Some((0, 2)));
        assert_eq!(order(&h), ["file1.rs", "file2.rs", "file0.rs", "file3.rs"]);
        assert_eq!(h.state().selected, 2, "the chosen tab is still chosen where it went");
        // A click without moving doesn't move it
        h.state_mut().moved = None;
        h.click(Role::Tab, "file3.rs");
        assert_eq!(h.state().moved, None);
        assert_eq!(h.state().selected, 3);
    }

    #[test]
    fn ctrl_shift_arrows_move_the_focused_tab() {
        let mut h = tabs(3, TabBarOptions { reorderable: true, closable: false, ..Default::default() });
        h.press(Key::Tab).press(Key::Tab);
        assert_eq!(h.focused().map(|n| n.label), Some("file0.rs".into()));
        h.shortcut(Modifiers::COMMAND_SHIFT, Key::Right);
        assert_eq!(order(&h), ["file1.rs", "file0.rs", "file2.rs"]);
        assert_eq!(h.focused().map(|n| n.label), Some("file0.rs".into()), "focus moves with it");
        assert_eq!(h.state().selected, 1);
    }

    #[test]
    fn marked_tabs_say_so_and_a_name_cut_short_is_its_tooltip() {
        let long = "a_tab_with_a_name_far_too_long_to_fit_in_the_bar_beside_the_other.rs";
        let mut h = Harness::new(move |ui| {
            let mut at = 0;
            let r = ui.tab_bar_marked("files", &mut at, &["file0.rs", "file1.rs", long], &[false, true, true], TabBarOptions { closable: true, ..Default::default() });
            assert_eq!(r.tabs.len(), 3, "each tab's own response");
        });
        h.set_size(vec2(240.0, 300.0)).step();
        assert_eq!(h.get(Role::Tab, "file0.rs").description, None);
        assert_eq!(h.get(Role::Tab, "file1.rs").description.as_deref(), Some("Unsaved changes"));
        assert_eq!(h.get(Role::Tab, long).description, Some(format!("{long} (unsaved changes)")));
    }

    #[test]
    fn a_pinned_tab_has_no_close_and_stays_first() {
        let mut h = tabs(3, TabBarOptions { reorderable: true, closable: true, pinned: 1, ..Default::default() });
        assert!(h.query(Role::Button, "Close file0.rs").is_none());
        h.get(Role::Button, "Close file1.rs");
        h.focus(Role::Tab, "file0.rs");
        h.press(Key::Delete);
        h.shortcut(Modifiers::COMMAND_SHIFT, Key::Right);
        assert_eq!(order(&h), ["file0.rs", "file1.rs", "file2.rs"], "neither closed nor moved");
        // Another isn't moved before it, by the keys or a drag
        h.focus(Role::Tab, "file1.rs");
        h.shortcut(Modifiers::COMMAND_SHIFT, Key::Left);
        assert_eq!(order(&h), ["file0.rs", "file1.rs", "file2.rs"]);
        let from = h.get(Role::Tab, "file2.rs").rect.center();
        let first = h.get(Role::Tab, "file0.rs").rect;
        h.drag_at(from, vec2(first.min.x + 2.0, first.center().y), 6);
        assert_eq!(order(&h), ["file0.rs", "file2.rs", "file1.rs"], "it lands after the pinned tab");
    }

    #[test]
    fn tabs_are_closed_by_their_buttons_and_delete() {
        let mut h = tabs(3, TabBarOptions { reorderable: false, closable: true, ..Default::default() });
        h.click(Role::Tab, "file2.rs");
        h.click(Role::Button, "Close file0.rs");
        assert_eq!(order(&h), ["file1.rs", "file2.rs"]);
        assert_eq!(h.state().selected, 1, "still on file2.rs");
        h.focus(Role::Tab, "file2.rs");
        h.press(Key::Delete);
        assert_eq!(order(&h), ["file1.rs"]);
        assert_eq!(h.state().selected, 0);
    }

    #[test]
    fn a_close_button_is_drawn_over_its_tab_and_its_title_stops_before_it() {
        let mut h = tabs(2, TabBarOptions { reorderable: false, closable: true, ..Default::default() });
        h.state_mut().names[1] = "a_tab_with_a_name_far_too_long_to_fit_in_the_bar_beside_the_other.rs".into();
        h.set_size(vec2(240.0, 300.0));
        for name in ["file0.rs", "a_tab_with_a_name_far_too_long_to_fit_in_the_bar_beside_the_other.rs"] {
            let close = format!("Close {name}");
            for hovered in [false, true] {
                if hovered {
                    h.hover(Role::Button, &close);
                } else {
                    h.hover_at(vec2(1.0, 290.0));
                }
                let tab = h.get(Role::Tab, name).rect;
                let button = h.get(Role::Button, &close).rect;
                let out = h.output();
                let is = |q: &Quad, r: Rect| q.rect == [r.min.x, r.min.y, r.max.x, r.max.y];
                let background = out.quads.iter().position(|q| q.kind == kind::SOLID && is(q, tab)).expect("the tab's background");
                // The cross (and its hover) come after the tab's background
                let cross: Vec<usize> = out.quads.iter().enumerate().filter(|(_, q)| q.kind == kind::CORNERS && button.contains(vec2(q.rect[0], q.rect[1]))).map(|(k, _)| k).collect();
                assert!(!cross.is_empty(), "{name}: its cross");
                assert!(cross.iter().all(|&k| k > background), "{name}: the cross over the tab");
                let hover = out.quads.iter().position(|q| q.kind == kind::SOLID && is(q, button));
                assert_eq!(hover.is_some(), hovered, "{name}");
                assert!(hover.is_none_or(|k| k > background), "{name}: its hover over the tab");
                // The title's letters (those starting in the tab) all end before the button
                let title: Vec<[f32; 4]> = out.quads.iter().filter(|q| q.kind == kind::GLYPH && tab.contains(vec2(q.rect[0], (q.rect[1] + q.rect[3]) * 0.5))).map(|q| q.rect).collect();
                assert!(!title.is_empty(), "{name}: its title");
                assert!(title.iter().all(|r| r[2] <= button.min.x + 0.5), "{name}: {title:?} before {button:?}");
            }
        }
        h.click(Role::Button, "Close file0.rs");
        assert_eq!(order(&h), ["a_tab_with_a_name_far_too_long_to_fit_in_the_bar_beside_the_other.rs"], "and it still closes its tab");
    }

    #[test]
    fn plain_tabs_still_choose_with_clicks_and_arrows() {
        let mut h = Harness::new_state(|ui, sel: &mut usize| {
            ui.tabs(sel, &["Scene", "Models", "Sounds"]);
        }, 0);
        h.click(Role::Tab, "Sounds");
        assert_eq!(*h.state(), 2);
        h.press(Key::Left);
        assert_eq!(*h.state(), 1);
        // (Three tabs, and the names/icons toggle plain tabs have as Web UI's do: `Ui::tabs`)
        let list = h.get(Role::TabList, "").id;
        assert_eq!(h.tree().descendants(list).into_iter().filter(|n| n.role == Role::Tab).count(), 3);
        h.get(Role::ToggleButton, "Show tabs as icons");
    }

    #[test]
    fn closing_every_tab_during_a_drag_ends_it() {
        let mut h = tabs(3, TabBarOptions { reorderable: true, closable: true, ..Default::default() });
        let from = h.get(Role::Tab, "file0.rs").rect.center();
        let past = h.get(Role::Tab, "file2.rs").rect;
        h.drag_hold(from, vec2(past.max.x - 2.0, past.center().y));
        h.state_mut().names.clear();
        h.step();
        assert!(h.all(Role::Tab).is_empty());
        h.state_mut().names = vec!["a.rs".into(), "b.rs".into()];
        h.release_at(vec2(past.max.x - 2.0, past.center().y));
        assert_eq!(h.state().moved, None, "the old drag asks for no move");
        assert_eq!(order(&h), ["a.rs", "b.rs"]);
    }

    /// A tab dragged off the bar says where it is, and let go there says where it was dropped,
    /// with no move in the bar: the app places it (a split, another pane).
    #[test]
    fn a_tab_dragged_off_the_bar_is_dropped_where_the_app_says() {
        type Seen = (usize, Option<(usize, Vec2)>, Option<(usize, usize)>);
        let mut h = Harness::new_state(
            |ui, s: &mut Seen| {
                let r = ui.tab_bar("t", &mut s.0, &["One", "Two"], TabBarOptions { reorderable: true, ..Default::default() });
                if r.dropped.is_some() {
                    s.1 = r.dropped;
                }
                if r.moved.is_some() {
                    s.2 = r.moved;
                }
            },
            (0, None, None),
        );
        h.set_size(vec2(400.0, 300.0)).step();
        let two = h.get(Role::Tab, "Two").rect.center();
        h.drag_at(two, vec2(200.0, 250.0), 8).step();
        let (at, p) = h.state().1.expect("dropped off the bar");
        assert_eq!(at, 1);
        assert!((p.y - 250.0).abs() < 1.0, "{p:?}");
        assert_eq!(h.state().2, None, "no move in the bar");
    }

    /// A drag follows its tab when the app adds or moves tabs before it meanwhile, and ends
    /// when its tab goes: it never moves the tab now at the place it started (2026-12-03).
    #[test]
    fn a_drag_follows_its_tab_when_the_tabs_change_and_ends_when_it_goes() {
        let end_of_bar = |h: &Harness<Tabs>| {
            let last = h.all(Role::Tab).into_iter().last().unwrap().rect;
            vec2(last.max.x + 1.0, last.center().y)
        };
        // A tab opened before it: it's still the one moved
        let mut h = tabs(3, TabBarOptions { reorderable: true, closable: false, ..Default::default() });
        let from = h.get(Role::Tab, "file0.rs").rect.center();
        let past = h.get(Role::Tab, "file1.rs").rect;
        h.drag_hold(from, vec2(past.max.x - 2.0, past.center().y));
        h.state_mut().names.insert(0, "new.rs".into());
        h.step();
        let end = end_of_bar(&h);
        h.release_at(end);
        assert_eq!(h.state().moved, Some((1, 3)));
        assert_eq!(order(&h), ["new.rs", "file1.rs", "file2.rs", "file0.rs"]);
        // Its tab closed meanwhile: no move, not even of the tab now in its place
        let mut h = tabs(3, TabBarOptions { reorderable: true, closable: false, ..Default::default() });
        let from = h.get(Role::Tab, "file0.rs").rect.center();
        h.drag_hold(from, vec2(past.max.x - 2.0, past.center().y));
        h.state_mut().names.remove(0);
        h.step();
        let end = end_of_bar(&h);
        h.release_at(end);
        assert_eq!(h.state().moved, None, "its tab went: no move");
        assert_eq!(order(&h), ["file1.rs", "file2.rs"]);
    }

    #[test]
    fn a_move_and_a_close_in_one_frame_close_the_tab_asked_for() {
        let mut h = tabs(3, TabBarOptions { reorderable: true, closable: true, ..Default::default() });
        h.focus(Role::Tab, "file0.rs");
        // (A frame takes every key it's given, not one: the widget's own order)
        h.ctx().whole_input = true;
        h.events(vec![InputEvent::Key(Key::Right), InputEvent::Key(Key::Delete)], Modifiers::COMMAND_SHIFT);
        assert_eq!(h.state().moved, Some((0, 1)));
        assert_eq!(order(&h), ["file1.rs", "file2.rs"], "file0.rs is the one closed");
    }

    #[test]
    fn keys_pressed_in_one_frame_each_count_in_order() {
        // Right twice from the last tab: round to the first (drawn already), then the second
        let mut h = Harness::new_state(
            |ui, s: &mut (usize, u32)| {
                ui.tab_bar("t", &mut s.0, &["a", "b", "c"], TabBarOptions::default());
                if ui.shortcut(Modifiers::NONE, Key::Right) {
                    s.1 += 1;
                }
            },
            (2usize, 0u32),
        );
        h.focus(Role::Tab, "c");
        // (A frame takes every key it's given, not one: the widget's own order)
        h.ctx().whole_input = true;
        h.events(vec![InputEvent::Key(Key::Right), InputEvent::Key(Key::Right)], Modifiers::NONE);
        assert_eq!(h.state().0, 1, "on b");
        assert_eq!(h.focused().map(|n| n.label), Some("b".into()));
        assert_eq!(h.state().1, 0, "neither Right went to the app");
        h.events(vec![InputEvent::Key(Key::End), InputEvent::Key(Key::Left), InputEvent::Key(Key::Home), InputEvent::Key(Key::Right)], Modifiers::NONE);
        assert_eq!(h.state().0, 1, "End, Left, Home, Right: on b");
        // A choice then Delete closes the tab chosen, which focus is on
        let mut h = tabs(4, TabBarOptions { reorderable: false, closable: true, ..Default::default() });
        h.focus(Role::Tab, "file1.rs");
        h.events(vec![InputEvent::Key(Key::Right), InputEvent::Key(Key::Delete)], Modifiers::NONE);
        assert_eq!(order(&h), ["file0.rs", "file1.rs", "file3.rs"], "file2.rs, moved to, is the one closed");
        assert_eq!(h.focused().map(|n| n.label), Some("file3.rs".into()), "the tab in its place");
    }

    #[test]
    fn focus_stays_on_a_tab_dragged_to_another_place() {
        let mut h = tabs(4, TabBarOptions { reorderable: true, closable: true, ..Default::default() });
        let from = h.get(Role::Tab, "file0.rs").rect.center();
        let past = h.get(Role::Tab, "file2.rs").rect;
        h.drag_at(from, vec2(past.max.x - 2.0, past.center().y), 8);
        assert_eq!(order(&h), ["file1.rs", "file2.rs", "file0.rs", "file3.rs"]);
        assert_eq!(h.focused().map(|n| n.label), Some("file0.rs".into()), "focus went with it");
        h.press(Key::Delete);
        assert_eq!(order(&h), ["file1.rs", "file2.rs", "file3.rs"], "Delete closes the tab dragged, not the one now in its old place");
    }

    #[test]
    fn closing_the_last_tab_leaves_focus_on_the_bar() {
        // (2026-12-03 review: focus went to nothing, so the next Tab started from the top)
        let mut h = tabs(1, TabBarOptions { reorderable: false, closable: true, ..Default::default() });
        h.click(Role::Tab, "file0.rs");
        h.press(Key::Delete);
        h.steps(3);
        assert!(order(&h).is_empty());
        assert_eq!(h.focused().map(|n| n.role), Some(Role::TabList), "the bar, where the tab was");
        h.press(Key::Tab);
        assert_eq!(h.focused().map(|n| n.label), Some("After".into()), "Tab goes on from there");
        // A tab the app opens there takes focus from the bar
        let mut h = tabs(1, TabBarOptions { reorderable: false, closable: true, ..Default::default() });
        h.click(Role::Tab, "file0.rs");
        h.press(Key::Delete);
        h.steps(3);
        h.state_mut().names.push("new.rs".into());
        h.steps(2);
        assert_eq!(h.focused().map(|n| n.label), Some("new.rs".into()));
    }

    #[test]
    fn focus_stays_on_its_tab_when_one_before_it_is_closed() {
        let mut h = tabs(4, TabBarOptions { reorderable: false, closable: true, ..Default::default() });
        h.click(Role::Tab, "file2.rs");
        // (A screen reader's press, which leaves focus where it was)
        h.request(Role::Button, "Close file0.rs", crate::access::AccessAction::Click);
        assert_eq!(order(&h), ["file1.rs", "file2.rs", "file3.rs"]);
        assert_eq!(h.focused().map(|n| n.label), Some("file2.rs".into()));
        h.press(Key::Delete);
        assert_eq!(order(&h), ["file1.rs", "file3.rs"]);
        // The focused tab closed: focus is on the one taking its place
        assert_eq!(h.focused().map(|n| n.label), Some("file3.rs".into()));
    }

    #[test]
    fn focus_follows_tabs_only_as_the_app_changes_them() {
        let names = ["a", "b", "c", "b"];
        // Moved as asked, or not
        assert_eq!(focus_after(&["b", "c", "a", "b"], 0, "a", Some((0, 2)), None), 2);
        assert_eq!(focus_after(&names, 0, "a", Some((0, 2)), None), 0, "the app didn't move it");
        // Closed before it, or itself
        assert_eq!(focus_after(&["b", "c", "b"], 1, "b", None, Some(0)), 0);
        assert_eq!(focus_after(&["a", "c", "b"], 1, "b", None, Some(1)), 1, "the tab in its place");
        assert_eq!(focus_after(&["a"], 1, "b", None, Some(1)), 0);
        // Changed the app's own way: the nearest of its name
        assert_eq!(focus_after(&["x", "c", "y", "b"], 1, "b", None, None), 3);
    }

    /// The pointer can move in the frame the button is let go, with no held frame since the
    /// press: a tab let go past others is moved there, and isn't chosen as a click.
    #[test]
    fn a_tab_let_go_past_others_in_the_frame_after_its_press_is_moved_there() {
        let mut h = tabs(4, TabBarOptions { reorderable: true, closable: false, ..Default::default() });
        let quick = |h: &mut Harness<_>, from: crate::geom::Vec2, to: crate::geom::Vec2| {
            use crate::input::{ButtonState, UiInput};
            h.hover_at(from);
            h.run(UiInput { pointer: Some(from), primary: ButtonState { down: true, pressed: true, released: false }, ..Default::default() });
            h.run(UiInput { pointer: Some(to), primary: ButtonState { down: false, pressed: false, released: true }, ..Default::default() });
            h.step();
        };
        let from = h.get(Role::Tab, "file1.rs").rect.center();
        let past = h.get(Role::Tab, "file2.rs").rect;
        quick(&mut h, from, vec2(past.max.x - 2.0, past.center().y));
        assert_eq!(h.state().moved, Some((1, 2)));
        assert_eq!(order(&h), ["file0.rs", "file2.rs", "file1.rs", "file3.rs"]);
        assert_eq!(h.state().selected, 0, "not chosen");
    }

    /// A tab dragged, then let go with no pointer (it left the window, or the window lost
    /// focus), stays where it was: there's no place it was dropped.
    #[test]
    fn a_tab_let_go_with_no_pointer_is_not_moved() {
        use crate::context::Context;
        use crate::geom::{Rect, Vec2};
        use crate::input::{ButtonState, UiInput};
        let mut ctx = Context::new();
        let (mut time, mut names, mut selected) = (0.0, vec!["a.rs".to_string(), "b.rs".into(), "c.rs".into()], 0);
        let mut frame = |pointer: Option<Vec2>, primary: ButtonState| {
            time += 0.05;
            let mut out = (Rect::NOTHING, None);
            ctx.run(UiInput { pointer, primary, time, ..Default::default() }, Rect::from_min_size(Vec2::ZERO, vec2(600.0, 200.0)), |ui| {
                let shown: Vec<&str> = names.iter().map(|n| n.as_str()).collect();
                let r = ui.tab_bar("files", &mut selected, &shown, TabBarOptions { reorderable: true, closable: false, ..Default::default() });
                out = (r.response.rect, r.moved);
                r.apply(&mut names, &mut selected);
            });
            out
        };
        let held = ButtonState { down: true, pressed: false, released: false };
        // (The last tab's right end: the bar's)
        let (bar, _) = frame(None, ButtonState::default());
        let from = vec2(bar.max.x - 8.0, bar.center().y);
        frame(Some(from), ButtonState::default());
        frame(Some(from), ButtonState { down: true, pressed: true, released: false });
        frame(Some(from - vec2(60.0, 0.0)), held);
        assert_eq!(frame(None, held).1, None, "held with the pointer gone");
        assert_eq!(frame(None, ButtonState { down: false, pressed: false, released: true }).1, None, "let go with no pointer");
        frame(None, ButtonState::default());
        assert_eq!(names, ["a.rs", "b.rs", "c.rs"]);
    }

    #[test]
    fn a_tab_dragged_away_and_back_is_not_chosen() {
        let mut h = tabs(3, TabBarOptions { reorderable: true, closable: false, ..Default::default() });
        let from = h.get(Role::Tab, "file1.rs").rect.center();
        let away = h.get(Role::Tab, "file2.rs").rect.center();
        h.drag_hold(from, away);
        h.release_at(from);
        assert_eq!(h.state().selected, 0, "a drag isn't a click");
        assert_eq!(h.state().moved, None);
        h.click(Role::Tab, "file1.rs");
        assert_eq!(h.state().selected, 1, "a click still chooses");
    }

    #[test]
    fn a_focused_tab_behind_a_dialog_takes_no_keys() {
        let mut h = Harness::new_state(
            |ui, s: &mut (Tabs, bool)| {
                let names: Vec<&str> = s.0.names.iter().map(|n| n.as_str()).collect();
                let r = ui.tab_bar("files", &mut s.0.selected, &names, TabBarOptions { reorderable: true, closable: true, ..Default::default() });
                r.apply(&mut s.0.names, &mut s.0.selected);
                ui.dialog(&mut s.1, "Sure?", |ui| { ui.button("Yes"); });
            },
            (Tabs { names: (0..3).map(|i| format!("file{i}.rs")).collect(), selected: 0, moved: None }, true),
        );
        h.step();
        // Focus given to a tab behind the open dialog, and keys in the same frame
        let tab = h.get(Role::Tab, "file1.rs").id;
        h.ctx().request_focus(tab);
        // (A frame takes every key it's given, not one: the widget's own order)
        h.ctx().whole_input = true;
        h.events(vec![InputEvent::Key(Key::Delete), InputEvent::Key(Key::Right)], Modifiers::NONE);
        assert_eq!(h.state().0.names, ["file0.rs", "file1.rs", "file2.rs"], "nothing closed");
        assert_eq!(h.state().0.selected, 0, "nothing chosen");
    }

    #[test]
    fn a_move_or_close_is_applied_to_the_apps_tabs() {
        let mv = |from, to, sel| {
            let mut v = vec!['a', 'b', 'c', 'd'];
            let mut s = sel;
            TabBarResponse { moved: Some((from, to)), ..Default::default() }.apply(&mut v, &mut s);
            (v.into_iter().collect::<String>(), s)
        };
        assert_eq!(mv(0, 2, 0), ("bcad".into(), 2));
        assert_eq!(mv(0, 2, 1), ("bcad".into(), 0));
        assert_eq!(mv(3, 0, 1), ("dabc".into(), 2));
        assert_eq!(mv(3, 0, 3), ("dabc".into(), 0));
        let mut v = vec![1, 2];
        let mut s = 1;
        TabBarResponse { closed: Some(1), ..Default::default() }.apply(&mut v, &mut s);
        assert_eq!((v, s), (vec![1], 0));
    }

    #[test]
    fn a_tab_drag_ends_when_a_modal_dialog_opens_over_it() {
        let mut h = Harness::new_state(
            |ui, s: &mut (Tabs, bool)| {
                let names: Vec<&str> = s.0.names.iter().map(|n| n.as_str()).collect();
                let r = ui.tab_bar("files", &mut s.0.selected, &names, TabBarOptions { reorderable: true, closable: false, ..Default::default() });
                s.0.moved = s.0.moved.or(r.moved);
                ui.dialog(&mut s.1, "Saved", |ui| ui.label("Done"));
            },
            (Tabs { names: (0..3).map(|i| format!("file{i}.rs")).collect(), selected: 0, moved: None }, false),
        );
        let from = h.get(Role::Tab, "file0.rs").rect.center();
        let past = h.get(Role::Tab, "file2.rs").rect;
        h.drag_hold(from, vec2(past.max.x - 2.0, past.center().y));
        // (The app opens a dialog while the tab is held)
        h.state_mut().1 = true;
        h.steps(2);
        h.release_at(vec2(past.max.x - 2.0, past.center().y));
        assert_eq!(h.state().0.moved, None, "letting go over the dialog moves no tab");
    }

    #[test]
    fn tab_after_a_key_in_one_frame_goes_on_from_the_tab_the_key_moved_to() {
        // Before, the tabs, After; focus on the first tab: Right then Tab reaches After
        let run = |keys: &[Key], together: bool, whole: bool| {
            let mut h = tabs(3, TabBarOptions::default());
            h.press(Key::Tab).press(Key::Tab);
            assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("file0.rs"));
            if together {
                h.ctx().whole_input = whole;
                h.events(keys.iter().map(|&k| InputEvent::Key(k)).collect(), Modifiers::NONE);
            } else {
                for &k in keys {
                    h.press(k);
                }
            }
            h.steps(3);
            (h.state().selected, h.focused().map(|n| n.label))
        };
        for keys in [[Key::Right, Key::Tab].as_slice(), &[Key::End, Key::Tab], &[Key::Right, Key::Right, Key::Tab]] {
            let apart = run(keys, false, false);
            assert_eq!(run(keys, true, false), apart, "{keys:?}");
            assert_eq!(run(keys, true, true), apart, "{keys:?} all in one frame");
        }
        assert_eq!(run(&[Key::Right, Key::Tab], false, false), (1, Some("After".into())));
    }

    /// The last tab closed with Delete and Tab pressed in the same frame: Tab goes on from the
    /// bar, where focus was left, to what follows it. (The bar was put in the Tab order before
    /// focus was moved to it, so Tab started from the window's first stop.)
    #[test]
    fn tab_in_the_frame_the_last_tab_closes_goes_on_from_the_bar() {
        let mut h = tabs(1, TabBarOptions { reorderable: false, closable: true, ..Default::default() });
        h.focus(Role::Tab, "file0.rs");
        h.events(vec![InputEvent::Key(Key::Delete), InputEvent::Key(Key::Tab)], Modifiers::NONE);
        h.steps(2);
        assert!(h.state().names.is_empty(), "closed");
        assert_eq!(h.focused().map(|n| n.label), Some("After".into()));
    }
}
