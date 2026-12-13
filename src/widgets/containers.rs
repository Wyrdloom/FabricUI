//! Groups, panels, collapsing sections, tree rows, scroll areas and tabs.

use crate::access::{AccessAction, Role};
use crate::context::{CursorIcon, Id};
use crate::look::SegmentLook;
use crate::paint::{Quad, kind};
use crate::geom::{Rect, Vec2, vec2};
use crate::ui::{Direction, Response, Sense, Ui};
use std::hash::Hash;

/// What `collapsing` returns: the header's response, and the body's result when open.
pub struct CollapsingResponse<R> {
    pub header: Response,
    pub body: Option<R>,
    pub open: bool,
}

/// A collapsing section's or tree item's open state, kept by its id.
#[derive(Default, Clone, Copy)]
pub(crate) struct OpenState {
    /// The user opened or shut it (or `restore_open_sections` did): until then it follows how
    /// its widget opens it, as the app changes that.
    pub known: bool,
    pub open: bool,
    /// How its widget opens it until told otherwise, as last drawn (None: not drawn since it
    /// was restored).
    pub default: Option<bool>,
}

/// How far a `side_scroll_area` is scrolled, and how tall it was drawn.
#[derive(Default, Clone, Copy)]
struct SideScrollState {
    offset: f32,
    drag_start: f32,
    height: f32,
}

impl OpenState {
    /// Holds nothing its widget doesn't start with (never opened or shut, or back as it was).
    pub(crate) fn at_rest(&self) -> bool {
        !self.known || self.default == Some(self.open)
    }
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
            let st = self.state::<OpenState>(Id(id));
            (st.known, st.open) = (true, open);
        }
    }
}

/// A filled rounded rectangle (a frame in the plain look, in the colour it was given).
fn solid_quad(r: Rect, color: crate::geom::Color, radius: f32) -> Quad {
    Quad { rect: [r.min.x, r.min.y, r.max.x, r.max.y], color: color.0, radius, kind: kind::SOLID, ..Default::default() }
}

#[derive(Default, Clone, Copy)]
pub(crate) struct ScrollState {
    offset: f32,
    content_height: f32,
    drag_start_offset: f32,
    /// Its content has been drawn and measured once (`scroll_area_fitted` sizes itself to it from then).
    measured: bool,
}

/// A scroll area `view` whose content was drawn scrolled to `offset` (of `max_offset`: past it
/// when the content shrank this frame), `seen` of it in sight, asked to bring `want` into sight:
/// where it scrolls to (as far as it can toward that: a rect taller than what's seen to its top),
/// and the part of `want` it can't bring into sight, where it is then, for the area round it
/// (none when all of it is seen). Requests are kept to what can be seen, never the whole view:
/// an area taller than the window, or partly scrolled out of the one round it, scrolled by its
/// view's edges, left what was asked for out of sight. With none of it in sight, it scrolls
/// `want` into its own view and the area round it shows the rest. A rect that isn't somewhere
/// (its top or bottom not a number, or infinite) scrolls nothing.
fn scroll_for(want: Rect, view: Rect, seen: Rect, offset: f32, max_offset: f32) -> (f32, Option<Rect>) {
    if !(want.min.y.is_finite() && want.max.y.is_finite()) {
        return (offset, None);
    }
    // (Where it is once the offset is kept to the content, which may have shrunk since it was
    // drawn: what's asked for moves with it)
    let base = super::list::clamp_offset(offset as f64, max_offset) as f32;
    let now = want.translate(vec2(0.0, offset - base));
    let none_seen = seen.max.y <= seen.min.y;
    let sight = if none_seen { view } else { seen };
    let need = if now.min.y < sight.min.y {
        now.min.y - sight.min.y
    } else if now.max.y > sight.max.y {
        (now.max.y - sight.max.y).min(now.min.y - sight.min.y)
    } else {
        0.0
    };
    let to = super::list::clamp_offset((base + need) as f64, max_offset) as f32;
    let moved = to - offset;
    // (Where the rect is now, kept to the view: the area round it can show no more of it)
    let at = want.translate(vec2(0.0, -moved));
    let part = Rect::from_min_max(vec2(at.min.x, at.min.y.max(view.min.y)), vec2(at.max.x, at.max.y.min(view.max.y)));
    let in_sight = !none_seen && part.min.y >= seen.min.y - 0.5 && part.max.y <= seen.max.y + 0.5;
    let rest = (part.max.y >= part.min.y && !in_sight).then_some(part);
    (to, rest)
}

/// The widths `fitted_boxes`' boxes took, last drawn.
#[derive(Default)]
struct FittedWidths(Vec<f32>);

/// While one of `fitted_boxes`' boxes is drawn: the most a widget in it was narrowed by to fit the room it had (text
/// ended with "…" or wrapped), which the box needs on top of what it took to show it whole. Kept in memory at
/// `NATURAL` only while a box is drawn.
#[derive(Default)]
struct Narrowed(f32);

/// Where `Narrowed` is kept.
fn natural_id() -> Id {
    Id::new("fabric-ui narrowed in a fitted box")
}

/// What one measuring what's drawn in it put aside: the one round it, if any (`narrowed_end` puts it back).
pub(crate) struct NarrowedOuter(Option<Box<dyn std::any::Any + Send>>);

/// Starts hearing `note_narrowed` from what's drawn next, for a container sized to what's in it (what's drawn in it
/// fits itself to the room it's given, so what it took is the room, not what it needs).
pub(crate) fn narrowed_begin(ctx: &mut crate::context::Context) -> NarrowedOuter {
    NarrowedOuter(ctx.memory.data.insert(natural_id(), Box::new(Narrowed::default())))
}

/// The most a widget drawn since `narrowed_begin` was narrowed by, the one round it heard again.
pub(crate) fn narrowed_end(ctx: &mut crate::context::Context, outer: NarrowedOuter) -> f32 {
    let narrowed = ctx.memory.data.remove(&natural_id()).and_then(|b| b.downcast::<Narrowed>().ok()).map_or(0.0, |n| n.0);
    if let Some(outer) = outer.0 {
        ctx.memory.data.insert(natural_id(), outer);
    }
    narrowed
}

impl Ui<'_> {
    /// A widget drawn `shown` wide that is `natural` wide with room to spare (its text cut short with "…", or
    /// wrapped): told to a fitted box being drawn round it, which takes what the widget took as its width (a widget
    /// fitted to the room it's given would otherwise keep the box in that room, never moving it where it shows whole).
    pub(crate) fn note_narrowed(&mut self, natural: f32, shown: f32) {
        let more = natural - shown;
        if more > 0.5
            && let Some(n) = self.ctx.memory.data.get_mut(&natural_id()).and_then(|b| b.downcast_mut::<Narrowed>())
        {
            n.0 = n.0.max(more);
        }
    }

    /// Whether a fitted box is being drawn round what's drawn now, so `note_narrowed` is heard (a widget measures
    /// its natural width for it only then).
    pub(crate) fn measuring_natural(&self) -> bool {
        self.ctx.memory.data.contains_key(&natural_id())
    }
}

/// The Tab stops a section's or tree row's body placed when it was last drawn open, and the
/// widget focused in it then when that isn't one (a menu's item, its menu opened from a widget
/// in it); kept at its id `.with("body")` only while there are any.
#[derive(Default)]
struct BodyStops(Vec<Id>);

impl ScrollState {
    /// Scrolled to its top, as it starts.
    pub(crate) fn at_rest(&self) -> bool {
        self.offset == 0.0
    }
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
        let node = self.next_id();
        self.access_node(node, Rect::from_min_size(start, vec2(w, 0.0)), Role::Group, "");
        let (r, used) = {
            let mut child = self.child_ui(inner, Direction::Vertical);
            child.access_parent = node;
            let r = f(&mut child);
            (r, child.used_rect())
        };
        let bottom = if used.height() > 0.0 { used.max.y } else { start.y + pad } + pad;
        let frame = Rect::from_min_max(start, vec2(start.x + w, bottom));
        self.ctx.painter.fill_placeholder(self.layer, bg_slot, frame, bg, radius);
        self.allocate(frame.size());
        self.set_access_rect(node, frame);
        (r, frame)
    }

    /// `count` boxes side by side, each only as wide as what's in it, wrapping onto another row when the next doesn't
    /// fit (2026-12-09, Erik: Task Proxy's filter boxes took a fixed share of the width each). Each is a padded frame
    /// of `bg` with a line of `line` round it (none for `None`), a group to a screen reader; `f` draws box `at`. A
    /// box's width is what it took when last drawn with room to spare; one not measured yet is drawn in the room left
    /// on its row (a frame is asked for when a width changes, so a box that should move does at once).
    pub fn fitted_boxes(&mut self, id_source: impl Hash, count: usize, bg: crate::geom::Color, line: Option<crate::geom::Color>, mut f: impl FnMut(usize, &mut Ui)) {
        let (pad, radius, gap) = (self.theme().group_padding, self.theme().radius, self.theme().item_spacing.x);
        let id = self.make_id(("fitted-boxes", id_source));
        let mut widths = std::mem::take(&mut self.ctx.state::<FittedWidths>(id).0);
        // (Not measured yet: taken as fitting, so it goes beside the others in the room left, as it will once measured)
        widths.resize(count, 0.0);
        let origin = self.cursor();
        let right = origin.x + self.available_width();
        let (mut x, mut y, mut row_h) = (origin.x, origin.y, 0.0f32);
        let mut changed = false;
        for (at, known) in widths.iter_mut().enumerate() {
            let want = *known + pad * 2.0;
            if x > origin.x && x + want > right {
                (x, y, row_h) = (origin.x, y + row_h + gap, 0.0);
            }
            let room = (right - x).max(pad * 2.0 + 1.0);
            let slot = self.ctx.painter.placeholder(self.layer, self.clip);
            let inner = Rect::from_min_max(vec2(x + pad, y + pad), vec2(x + room - pad, y + pad + 1e5));
            let node = self.next_id();
            self.access_node(node, Rect::from_min_size(vec2(x, y), vec2(room, 0.0)), Role::Group, "");
            // (What's in it fits itself to the room it's given, its text ending with "…" or wrapping; what it was
            // narrowed by is told here, so the box takes its whole width, not the room it was given)
            let outer = narrowed_begin(self.ctx);
            let used = {
                let mut child = self.child_ui(inner, Direction::Vertical);
                child.access_parent = node;
                child.push_id(("box", at), |ui| f(at, ui));
                child.used_rect()
            };
            let narrowed = narrowed_end(self.ctx, outer);
            let (w, h) = if used.min.x.is_finite() { (used.max.x - inner.min.x, used.max.y - inner.min.y) } else { (0.0, 0.0) };
            // With room to spare it took what it needs; filling the room, or narrowed to fit it, it needs that at least
            let measured = if narrowed <= 0.0 && w < inner.width() - 0.5 { w } else { (w + narrowed).max(*known) };
            if (measured - *known).abs() > 0.5 {
                *known = measured;
                changed = true;
            }
            let frame = Rect::from_min_size(vec2(x, y), vec2(w + pad * 2.0, h + pad * 2.0));
            self.ctx.painter.fill_placeholder(self.layer, slot, frame, bg, radius);
            if let Some(line) = line {
                self.paint_stroke(frame, line, radius, 1.0);
            }
            self.set_access_rect(node, frame);
            x += frame.width() + gap;
            row_h = row_h.max(frame.height());
        }
        self.ctx.state::<FittedWidths>(id).0 = widths;
        if changed {
            self.ctx.request_repaint_after(0.0);
        }
        let bottom = if count == 0 { origin.y } else { y + row_h };
        self.allocate(vec2(right - origin.x, bottom - origin.y));
    }

    /// A page's segment, across the available width: framed in the theme's segment look (an angled one's cut corners,
    /// a neon one's glow), filled see-through as Web UI's segments are so the page shows through, `pad` inside.
    pub fn segment<R>(&mut self, pad: f32, f: impl FnOnce(&mut Ui) -> R) -> R {
        let (radius, bg) = (self.theme().radius, self.theme().segment_bg());
        self.framed(pad, radius, bg, None, f)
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
        // The frame is drawn in the theme's segment look behind the content, once its height is
        // known: its quads are kept for it now
        let count = if theme.segment == SegmentLook::Plain { 1 } else { SegmentLook::MAX_QUADS };
        let slots: Vec<Option<usize>> = (0..count).map(|_| self.ctx.painter.placeholder(self.layer, self.clip)).collect();
        let node = self.next_id();
        self.access_node(node, Rect::from_min_size(start, vec2(w, 0.0)), if title.is_some() { Role::Region } else { Role::Group }, title.unwrap_or(""));
        let mut top = start.y + pad;
        if let Some(t) = title {
            let h = theme.row_height + 4.0;
            let bar = Rect::from_min_size(start, vec2(w, h));
            // The bar follows the look's corners along the top
            let [tl, tr, _, _] = theme.segment.radii(radius);
            if theme.segment == SegmentLook::Plain {
                self.paint_rect(bar, theme.header_bg, radius);
            } else {
                self.ctx.painter.box_corners(self.layer, self.clip, bar, theme.header_bg, [tl, tr, 0.0, 0.0], 0.0, false);
            }
            // Titles are in the heading font, and in capitals spaced out when headings are
            let g = self.layout_titled(t, theme.text_size);
            // (A title wider than its bar ends with "…": it ran on past the panel. A screen reader reads all of it)
            let room = w - pad * 2.0;
            let cut = room.is_finite() && room > 0.0 && g.size.x > room + 0.5;
            if cut {
                self.note_narrowed(g.size.x, room);
            }
            let g = if cut { self.layout_titled_fitted(t, theme.text_size, room).0 } else { g };
            self.paint_galley(vec2(bar.min.x + pad, bar.center().y - g.size.y * 0.5), &g, theme.strong_text);
            // (Its whole text the bar's tooltip when cut, and the panel's description to a screen reader)
            if cut {
                let r = self.interact(bar, node, Sense::HOVER);
                self.tooltip(&r, t);
            }
            top = start.y + h + pad;
        }
        let inner = Rect::from_min_max(vec2(start.x + pad, top), vec2(start.x + w - pad, top + 1e5));
        let (r, used) = {
            let mut child = self.child_ui(inner, Direction::Vertical);
            child.access_parent = node;
            let r = f(&mut child);
            (r, child.used_rect())
        };
        let bottom = if used.height() > 0.0 { used.max.y } else { top } + pad;
        let frame = Rect::from_min_max(start, vec2(start.x + w, bottom));
        let quads = if theme.segment == SegmentLook::Plain { vec![solid_quad(frame, bg, radius)] } else { theme.segment.quads(frame, bg, &theme, self.ctx.page) };
        for (i, slot) in slots.into_iter().enumerate() {
            self.ctx.painter.fill_placeholder_quad(self.layer, slot, quads.get(i).copied().unwrap_or_default());
        }
        self.allocate(frame.size());
        self.set_access_rect(node, frame);
        self.flow_placed(start.y);
        r
    }

    /// Draws the body of section `id` with `f` while `open`. Shut with keyboard focus in what it
    /// showed last frame, focus goes to `to` (its header), never nowhere, so Tab goes on from it.
    pub(crate) fn section_body<R>(&mut self, id: Id, to: Id, open: bool, f: impl FnOnce(&mut Ui) -> R) -> Option<R> {
        let key = id.with("body");
        let was = self.ctx.take_state::<BodyStops>(key);
        if !open {
            if self.ctx.memory.focus.is_some_and(|f| was.0.contains(&f)) {
                self.ctx.request_focus(to);
            }
            return None;
        }
        let from = self.ctx.memory.focus_order.len();
        let nodes = self.ctx.access.len();
        let r = f(self);
        let mut stops: Vec<Id> = self.ctx.memory.focus_order.get(from..).unwrap_or_default().iter().map(|(id, _)| *id).collect();
        // (Focus on a widget drawn in it that isn't a Tab stop: a menu's item, or the menu, from
        // a context menu of a widget in it)
        if let Some(focus) = self.ctx.memory.focus
            && !stops.contains(&focus)
            && self.ctx.access.nodes().get(nodes..).is_some_and(|drawn| drawn.iter().any(|n| n.id == focus))
        {
            stops.push(focus);
        }
        if !stops.is_empty() {
            *self.ctx.state::<BodyStops>(key) = BodyStops(stops);
        }
        Some(r)
    }

    pub(crate) fn open_state(&mut self, id: Id, default_open: bool) -> bool {
        let st = self.ctx.state::<OpenState>(id);
        // (Opened or shut since this gave it out: by the user, as only its widget's clicks, keys
        // and a screen reader's requests change it)
        if st.default.is_some_and(|d| d != st.open) {
            st.known = true;
        }
        if !st.known {
            st.open = default_open;
        }
        st.default = Some(default_open);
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
        let asked = self.take_access_request(id, |a| matches!(a, AccessAction::Expand | AccessAction::Collapse));
        let want = match asked {
            Some(AccessAction::Expand) => Some(true),
            Some(AccessAction::Collapse) => Some(false),
            _ if header.clicked => Some(!open),
            _ => None,
        };
        // (Known as the user's choice at once, not when next drawn: 2026-12-03, `open_sections`
        // left it out until then)
        if let Some(w) = want {
            open = w;
            let st = self.ctx.state::<OpenState>(id);
            (st.known, st.open) = (true, open);
        }
        if header.hovered {
            self.paint_rect(row, theme.header_bg, theme.radius);
            self.set_cursor_icon(CursorIcon::PointingHand);
        }
        let a = theme.text_size * 0.5;
        let arrow = Rect::from_min_size(vec2(row.min.x + 4.0, row.center().y - a * 0.5), vec2(a, a));
        self.ctx.painter.triangle(self.layer, self.clip, arrow, theme.weak_text, open);
        // (A title wider than its row ends with "…", its whole text the header's tooltip: it ran on past the row)
        let room = row.max.x - arrow.max.x - 8.0 - 4.0;
        let (g, cut) = self.layout_text_fitted(title, theme.text_size, room);
        if cut && self.measuring_natural() {
            let whole = self.layout_text(title, theme.text_size, None).size.x;
            self.note_narrowed(whole, room);
        }
        self.paint_galley(vec2(arrow.max.x + 8.0, row.center().y - g.size.y * 0.5), &g, theme.strong_text);
        self.access(&header, Role::Button, title).expanded = Some(open);
        if cut {
            self.tooltip(&header, title);
        }
        // (Its body's ids from its own, so opening or shutting it doesn't move the ids of the
        // widgets after it)
        let body = self.section_body(id, id, open, |ui| ui.with_access_parent(id, |ui| ui.push_id(id, |ui| ui.indent(f))));
        CollapsingResponse { header, body, open }
    }

    /// `scroll_area`, but only as tall as its content (measured when last drawn), at most
    /// `most` points (`f32::INFINITY`: down to the bottom of this UI), scrolling past that: a
    /// dialog's fields that need a few rows take a few rows. Content that grows or shrinks asks
    /// for a frame, so the area follows it at once.
    pub fn scroll_area_fitted<R>(&mut self, id_source: impl Hash, most: f32, f: impl FnOnce(&mut Ui) -> R) -> R {
        let id = self.make_id(("scroll", &id_source));
        let most = if most.is_finite() { most.max(0.0) } else { self.fill_height() };
        let before = *self.ctx.state::<ScrollState>(id);
        let height = if before.measured && before.content_height.is_finite() { before.content_height.min(most) } else { most };
        let r = self.scroll_area(id_source, height, f);
        let after = *self.ctx.state::<ScrollState>(id);
        if !before.measured || (after.content_height.min(most) - height).abs() > 0.5 {
            self.request_repaint();
        }
        self.ctx.state::<ScrollState>(id).measured = true;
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
        // (A height that isn't one, or none at all, is down to the bottom of what can be seen)
        let h = if height.is_finite() { height.max(0.0) } else { self.fill_height() };
        let view = Rect::from_min_size(start, vec2(w, h));
        let mut st = *self.ctx.state::<ScrollState>(id);
        // (Kept from a frame before: one that isn't a number is none)
        for v in [&mut st.offset, &mut st.content_height, &mut st.drag_start_offset] {
            if !v.is_finite() {
                *v = 0.0;
            }
        }
        let bar_w = theme.scrollbar_width;
        let content_rect = Rect::from_min_max(vec2(view.min.x, view.min.y - st.offset), vec2(view.max.x - bar_w - 2.0, view.min.y - st.offset + 1e6));
        self.access_node(id, view, Role::ScrollView, "");
        let requests = self.scroll_request_seq();
        let shown = h > 0.0 && if self.scroll_view.is_some() { self.revealable(view) } else { view.intersect(&self.clip).is_positive() };
        let (drawn_at, focus_before) = (st.offset, self.focus_drawn_before());
        let clip = self.clip.intersect(&view);
        // (Whether an area inside this one makes room for what's covered, told by those drawn inside it alone)
        let room_round = self.ctx.cover_room_at.take();
        let (r, used) = {
            // (Its content's ids are from the area's own, not its place among this UI's widgets: something shown
            // above it never moves them, and with them the focus, a field's caret and what its widgets keep)
            let mut child = self.child_ui_with_id(content_rect, Direction::Vertical, id.with("content"));
            child.clip = clip;
            child.access_parent = id;
            // (What it and the areas round it can show of its content: anything up and down, as
            // far across as it's seen, while some of it can be brought into sight; nothing in a
            // pane shut to nothing, say)
            child.scroll_view = Some(if shown { Rect::from_min_max(vec2(clip.min.x, f32::NEG_INFINITY), vec2(clip.max.x, f32::INFINITY)) } else { Rect::NOTHING });
            let r = f(&mut child);
            (r, child.used_rect())
        };
        st.content_height = if used.height() > 0.0 { used.max.y - content_rect.min.y } else { 0.0 };
        // (Room at its end for what's covered at its bottom, so its last lines scroll up clear of it, when it scrolls at
        // all: none for content that fits its view, nor when its content ends with an area inside it that made that
        // room, which scrolls its own last lines clear. Room for those gave a page that fills its pane and scrolls its
        // own body a second scrollbar round it, 2026-12-11)
        let inner_room = self.ctx.cover_room_at.take();
        let mut made_room = None;
        if let Some(y) = self.ctx.covered_below().filter(|y| view.max.y > *y && st.content_height > h + 0.5) {
            if inner_room.is_some_and(|bottom| used.max.y <= bottom + 0.5) {
                made_room = inner_room;
            } else {
                st.content_height += view.max.y - y;
                made_room = Some(view.max.y);
            }
        }
        self.ctx.cover_room_at = made_room.or(room_round);
        let max_offset = super::list::scroll_range(st.content_height as f64, h as f64) as f32;
        // Something in it asked to be brought into view (a tree's item moved to with a key);
        // behind an open modal dialog, nothing scrolls, and the request goes to no area round it
        if let Some(want) = self.take_scroll_request(requests).filter(|_| !self.behind_modal()) {
            // (In sight is in the window too: a dialog's or a popup's clip is everything)
            let (offset, rest) = scroll_for(want, view, self.seen_clip().intersect(&view), st.offset, max_offset);
            st.offset = offset;
            // (What it couldn't show, at its end or partly out of sight itself, goes to the area
            // round it: a popup or dialog drops it, and behind a modal dialog nothing takes it)
            if let Some(rest) = rest {
                self.scroll_to_rect(rest);
            }
        }
        // The wheel scrolls the innermost area under the pointer
        if max_offset > 0.0 {
            st.offset -= self.take_wheel_y(view);
        }
        // Scrollbar
        if max_offset > 0.0 {
            let track = Rect::from_min_max(vec2(view.max.x - bar_w, view.min.y), view.max);
            let (mut offset, mut drag_start) = (st.offset as f64, st.drag_start_offset as f64);
            self.scrollbar(id.with("bar"), track, false, st.content_height as f64, &mut offset, &mut drag_start);
            (st.offset, st.drag_start_offset) = (offset as f32, drag_start as f32);
        }
        st.offset = super::list::clamp_offset(st.offset as f64, max_offset) as f32;
        // (Scrolled after its content was drawn: the focused widget in it is in sight, or not,
        // where it moved to)
        self.focus_scrolled(focus_before, vec2(0.0, drawn_at - st.offset), clip);
        *self.ctx.state::<ScrollState>(id) = st;
        self.allocate(vec2(w, h));
        r
    }

    /// Content `content_w` points wide in the width this UI has left, scrolled sideways when it's
    /// wider: by the wheel's sideways turn or Shift with the wheel over it, or by dragging the
    /// scrollbar drawn under it. As tall as its content (and the scrollbar), its offset kept under
    /// `id_source`. For a grid an app draws itself (a plugin's table), as `table` scrolls its
    /// columns; content that fits is drawn as it is.
    pub fn side_scroll_area<R>(&mut self, id_source: impl Hash, content_w: f32, f: impl FnOnce(&mut Ui) -> R) -> R {
        let theme = self.theme().clone();
        let id = self.make_id(("side-scroll", id_source));
        let start = self.cursor();
        let view_w = self.available_width().max(1.0);
        let content_w = if content_w.is_finite() { content_w.max(0.0) } else { view_w };
        let max_offset = super::list::scroll_range(content_w as f64, view_w as f64) as f32;
        let mut st = *self.ctx.state::<SideScrollState>(id);
        if !st.offset.is_finite() {
            st.offset = 0.0;
        }
        // The wheel over it, from what was drawn last frame (its height is known after)
        if max_offset > 0.0 {
            let seen = Rect::from_min_size(start, vec2(view_w, st.height.max(1.0)));
            let wheel = self.wheel_over(seen);
            if wheel.x != 0.0 {
                st.offset -= self.take_wheel_x(seen);
            } else if wheel.y != 0.0 && self.modifiers().shift {
                st.offset -= self.take_wheel_y(seen);
            }
        }
        st.offset = super::list::clamp_offset(st.offset as f64, max_offset) as f32;
        let content = Rect::from_min_size(vec2(start.x - st.offset, start.y), vec2(content_w.max(view_w), 1e6));
        let view = Rect::from_min_max(vec2(start.x, f32::NEG_INFINITY), vec2(start.x + view_w, f32::INFINITY));
        let clip = self.clip.intersect(&view);
        let (r, used) = {
            // (Its content's ids are from its own, as a scroll area's are: something shown above never moves them)
            let mut child = self.child_ui_with_id(content, Direction::Vertical, id.with("content"));
            child.clip = clip;
            let r = f(&mut child);
            (r, child.used_rect())
        };
        let mut height = if used.height() > 0.0 { used.max.y - start.y } else { 0.0 };
        if max_offset > 0.0 {
            let bar = theme.scrollbar_width;
            let track = Rect::from_min_size(vec2(start.x, start.y + height + 2.0), vec2(view_w, bar));
            let (mut offset, mut drag) = (st.offset as f64, st.drag_start as f64);
            self.scrollbar(id.with("bar"), track, true, content_w as f64, &mut offset, &mut drag);
            st.offset = super::list::clamp_offset(offset, max_offset) as f32;
            st.drag_start = drag as f32;
            height += bar + 4.0;
        }
        st.height = height;
        *self.ctx.state::<SideScrollState>(id) = st;
        self.allocate(vec2(view_w, height));
        r
    }

    /// A row of tabs, wrapping onto more rows when they don't fit; sets `selected` when one is
    /// clicked or moved to with Left and Right (see `tab_bar` for tabs that are dragged into
    /// another order or closed).
    pub fn tabs(&mut self, selected: &mut usize, names: &[&str]) -> Response {
        let id = self.next_id();
        // (With Web UI's names/icons toggle)
        self.tab_bar_with_id(id, selected, names, super::tab_bar::TabBarOptions { views: true, ..Default::default() }).response
    }

    /// Height left below the cursor.
    pub fn available_height(&self) -> f32 {
        (self.max_rect().max.y - self.cursor().y).max(0.0)
    }

    /// The height a widget filling the rest of this UI takes: the height left, but no taller
    /// than what can be seen of it (inside a scroll area the UI goes on a million points down,
    /// and inside a frame a hundred thousand, past anything shown). In a popup or a dialog,
    /// whose clip is everything, down to the window's bottom at most.
    pub(crate) fn fill_height(&self) -> f32 {
        let seen = self.seen_clip().height();
        let mut seen = if seen.is_nan() { 0.0 } else { seen.max(0.0) };
        if let Some(window) = self.ctx.window_rect()
            && self.clip.max.y > window.max.y {
                seen = seen.min((window.max.y - self.cursor().y).max(0.0));
            }
        self.available_height().min(seen)
    }

    /// What can be seen of this UI: its clip, in the window (a popup's or a dialog's clip is
    /// everything, as it's drawn over every other area).
    pub(crate) fn seen_clip(&self) -> Rect {
        match self.ctx.window_rect() {
            Some(window) => self.clip.intersect(&window),
            None => self.clip,
        }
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

    /// A field in a scroll area keeps its focus while typing makes something show above the area
    /// (an app's "unsaved changes" warning): the area's content keeps its ids (2026-12-06: they
    /// moved with the widgets above, so the field lost focus after the first key).
    #[test]
    fn a_field_in_a_scroll_area_keeps_focus_when_something_shows_above_the_area() {
        use crate::access::Role;
        use crate::harness::Harness;
        for side in [false, true] {
            let mut h = Harness::new_state(
                move |ui, text: &mut String| {
                    if !text.is_empty() {
                        ui.label("Not saved");
                    }
                    if side {
                        ui.side_scroll_area("grid", 900.0, |ui| ui.text_edit(text, "Field"));
                    } else {
                        ui.scroll_area("page", 300.0, |ui| ui.text_edit(text, "Field"));
                    }
                },
                String::new(),
            );
            h.step();
            h.focus(Role::TextInput, "Field");
            h.type_text("abc");
            assert_eq!(h.state(), "abc", "sideways: {side}");
        }
    }

    /// A fitted scroll area whose content fits, but measures a hair taller or shorter from frame to frame (float
    /// rounding, as in a dialog centred by its own size), never scrolls: the wheel over it goes to the area round it
    /// every frame, and nothing asks for frames while idle (2026-12-09: the Add Trigger dialog's scrollbar showed and
    /// hid frame after frame, the area scrolling a thousandth of a point whenever its content measured that taller).
    #[test]
    fn a_fitted_area_whose_content_differs_only_by_rounding_never_scrolls() {
        use crate::harness::Harness;
        use crate::input::UiInput;
        let mut h = Harness::new_state(
            |ui, frame: &mut u32| {
                *frame += 1;
                ui.scroll_area("outer", 200.0, |ui| {
                    ui.label("Top");
                    ui.scroll_area_fitted("fields", 150.0, |ui| {
                        ui.allocate(crate::geom::vec2(10.0, if frame.is_multiple_of(2) { 100.001 } else { 100.0 }));
                    });
                    ui.allocate(crate::geom::vec2(10.0, 600.0));
                });
            },
            0,
        );
        h.set_size(crate::geom::vec2(400.0, 300.0)).steps(4);
        assert!(!h.step().needs_repaint && !h.step().needs_repaint, "idle, it asks for no frames");
        let top = h.get_label("Top").rect.min.y;
        let over = top + h.get_label("Top").rect.height() + 50.0;
        for _ in 0..8 {
            h.run(UiInput { pointer: Some(crate::geom::vec2(100.0, over)), wheel: crate::geom::vec2(0.0, -10.0), ..Default::default() });
        }
        h.step();
        let moved = top - h.get_label("Top").rect.min.y;
        assert!((moved - 80.0).abs() < 0.5, "every turn of the wheel scrolled the area round it: {moved}");
    }

    /// With something over the bottom of the UI (`Context::set_covered_below`), a scroll area reaching under it has as
    /// much more room at its end, so its last line scrolls up clear of what covers it; scrolled all the way, it ends
    /// above that line rather than under it.
    #[test]
    fn a_scroll_area_under_a_covered_bottom_scrolls_its_end_clear_of_it() {
        use crate::harness::Harness;
        use crate::input::UiInput;
        let mut h = Harness::new_state(
            |ui, covered: &mut bool| {
                let below = ui.max_rect().max.y - 50.0;
                ui.ctx().set_covered_below(covered.then_some(below));
                ui.scroll_area("page", f32::INFINITY, |ui| {
                    for n in 0..60 {
                        ui.label(&format!("Line {n}"));
                    }
                });
                ui.ctx().set_covered_below(None);
            },
            true,
        );
        h.set_size(crate::geom::vec2(400.0, 300.0)).steps(2);
        for _ in 0..40 {
            h.run(UiInput { pointer: Some(crate::geom::vec2(100.0, 100.0)), wheel: crate::geom::vec2(0.0, -400.0), ..Default::default() });
        }
        h.step();
        let last = h.get_label("Line 59").rect;
        assert!(last.max.y <= 250.0 + 0.5, "the last line clear of what covers the bottom: {last:?}");
        // Uncovered, it scrolls only to its end, at the bottom
        *h.state_mut() = false;
        h.steps(2);
        let last = h.get_label("Line 59").rect;
        assert!(last.max.y > 250.0, "no room added: {last:?}");
    }

    /// An area round one that makes the covered room itself, its content ending with that area, adds none of its own:
    /// added twice, a page scrolling its own body under its header got a second scrollbar round it, 2026-12-11.
    #[test]
    fn an_area_ending_with_one_that_makes_the_covered_room_adds_none() {
        use crate::harness::Harness;
        use crate::input::UiInput;
        let mut h = Harness::new(|ui| {
            let below = ui.max_rect().max.y - 50.0;
            ui.ctx().set_covered_below(Some(below));
            ui.scroll_area("outer", f32::INFINITY, |ui| {
                ui.label("Header");
                let rest = 300.0 - (ui.cursor().y - ui.max_rect().min.y);
                ui.scroll_area("inner", rest, |ui| {
                    for n in 0..60 {
                        ui.label(&format!("Line {n}"));
                    }
                });
            });
            ui.ctx().set_covered_below(None);
        });
        h.set_size(crate::geom::vec2(400.0, 300.0)).steps(2);
        let top = h.get_label("Header").rect.min.y;
        // (The wheel over the header, outside the inner area, scrolls only the outer one)
        for _ in 0..5 {
            h.run(UiInput { pointer: Some(crate::geom::vec2(30.0, top + 5.0)), wheel: crate::geom::vec2(0.0, -400.0), ..Default::default() });
        }
        h.step();
        assert_eq!(h.get_label("Header").rect.min.y, top, "the outer area has nothing to scroll");
        // (The inner one still scrolls its last line clear of what covers the bottom)
        for _ in 0..40 {
            h.run(UiInput { pointer: Some(crate::geom::vec2(100.0, 150.0)), wheel: crate::geom::vec2(0.0, -400.0), ..Default::default() });
        }
        h.step();
        assert!(h.get_label("Line 59").rect.max.y <= 250.0 + 0.5);
    }

    /// Content that fits its area gets no room for what covers the bottom: there's nothing to scroll, and the room
    /// alone gave it a scrollbar.
    #[test]
    fn content_that_fits_gets_no_covered_room() {
        use crate::harness::Harness;
        use crate::input::UiInput;
        let mut h = Harness::new(|ui| {
            let below = ui.max_rect().max.y - 50.0;
            ui.ctx().set_covered_below(Some(below));
            ui.scroll_area("page", f32::INFINITY, |ui| {
                ui.label("Top");
                let rest = 300.0 - (ui.cursor().y - ui.max_rect().min.y);
                ui.allocate(crate::geom::vec2(100.0, rest));
            });
            ui.ctx().set_covered_below(None);
        });
        h.set_size(crate::geom::vec2(400.0, 300.0)).steps(2);
        let top = h.get_label("Top").rect.min.y;
        h.run(UiInput { pointer: Some(crate::geom::vec2(30.0, top + 5.0)), wheel: crate::geom::vec2(0.0, -400.0), ..Default::default() });
        h.step();
        assert_eq!(h.get_label("Top").rect.min.y, top);
    }

    /// Fitted boxes are as wide as what's in each, side by side while they fit, and the next goes to a row of its
    /// own when it doesn't.
    #[test]
    fn fitted_boxes_are_as_wide_as_their_content_and_wrap_when_they_dont_fit() {
        use crate::access::Role;
        use crate::harness::Harness;
        let draw = |ui: &mut crate::ui::Ui| {
            let bg = ui.theme().group_bg;
            ui.fitted_boxes("filters", 3, bg, None, |at, ui| {
                ui.horizontal_wrapped(|ui| {
                    match at {
                        0 => ui.button("Short"),
                        1 => ui.button("A much longer button than the first"),
                        _ => ui.button("Third"),
                    };
                });
            });
            ui.button("After");
        };
        let mut h = Harness::new(draw);
        h.set_size(crate::geom::vec2(1200.0, 400.0)).steps(3);
        let (short, long, third) = (h.get(Role::Button, "Short").rect, h.get(Role::Button, "A much longer button than the first").rect, h.get(Role::Button, "Third").rect);
        assert!(short.min.y == long.min.y && long.min.y == third.min.y, "one row: {short:?} {long:?} {third:?}");
        assert!(long.min.x - short.max.x < 60.0, "the first box only as wide as its button: {short:?} {long:?}");
        assert!(h.get(Role::Button, "After").rect.min.y > third.max.y, "what follows goes under them");
        let mut narrow = Harness::new(draw);
        narrow.set_size(crate::geom::vec2(320.0, 400.0)).steps(3);
        let (short, third) = (narrow.get(Role::Button, "Short").rect, narrow.get(Role::Button, "Third").rect);
        assert!(third.min.y > short.max.y, "wrapped onto another row when narrow: {short:?} {third:?}");
    }

    /// A box whose widget fits itself to the room it's given (a button, label or heading ending with "…", a
    /// checkbox's label or wrapped text wrapping, a combo in a row) still takes the widget's whole width: one whose text
    /// grows past what's left of its row goes to a row of its own, where it shows whole, rather than staying cut short
    /// beside the others (it took the room it was given as its width, and kept it).
    #[test]
    fn a_fitted_box_whose_widget_fits_itself_to_its_room_still_moves_where_it_shows_whole() {
        use crate::access::Role;
        use crate::harness::Harness;
        const WIDE: &str = "Only the tasks of this project and its parts";
        for kind in 0..6 {
            let mut h = Harness::new_state(
                move |ui: &mut crate::ui::Ui, text: &mut &'static str| {
                    let text = *text;
                    let bg = ui.theme().group_bg;
                    ui.fitted_boxes("filters", 2, bg, None, |at, ui| {
                        if at == 0 {
                            ui.button("Filters on this side");
                            return;
                        }
                        match kind {
                            0 => drop(ui.button(text)),
                            1 => drop(ui.label(text)),
                            2 => drop(ui.heading(text)),
                            3 => drop(ui.checkbox(&mut false, text)),
                            4 => drop(ui.wrapped_label(text)),
                            _ => drop(ui.horizontal(|ui| ui.combo(text, &mut 0, &["One"]))),
                        }
                    });
                },
                "Mine",
            );
            h.set_size(crate::geom::vec2(400.0, 400.0)).steps(2);
            let first = h.get(Role::Button, "Filters on this side").rect;
            let roles = [Role::Button, Role::Label, Role::Heading, Role::CheckBox, Role::Label, Role::ComboBox];
            let short = h.get(roles[kind], "Mine").rect;
            assert!((short.min.y - first.min.y).abs() < 20.0, "kind {kind}: a short one beside the first: {short:?}");
            *h.state_mut() = WIDE;
            h.steps(4);
            let node = h.get(roles[kind], WIDE);
            assert!(node.rect.min.y > first.max.y, "kind {kind} on a row of its own: {:?} after {first:?}", node.rect);
            assert_eq!(node.description, None, "kind {kind} shown whole, not ending with \u{2026}");
            assert!(node.rect.height() < 40.0, "kind {kind} on one line: {:?}", node.rect);
        }
    }

    /// Content wider than the room scrolls sideways with the wheel's sideways turn (or Shift with
    /// the wheel), clipped to the room, and content that fits doesn't move.
    #[test]
    fn a_side_scroll_area_scrolls_wide_content_sideways() {
        use crate::access::Role;
        use crate::harness::Harness;
        let mut h = Harness::new(|ui: &mut crate::ui::Ui| {
            ui.side_scroll_area("wide", 900.0, |ui| {
                ui.horizontal(|ui| {
                    ui.allocate(crate::geom::vec2(820.0, 20.0));
                    ui.button("Far");
                });
            });
            ui.side_scroll_area("narrow", 100.0, |ui| ui.button("Near"));
        });
        h.set_size(crate::geom::vec2(400.0, 300.0)).step();
        let before = h.get(Role::Button, "Far").rect;
        assert!(before.min.x > 400.0, "out of view to start with: {before:?}");
        for _ in 0..10 {
            h.scroll_at(crate::geom::vec2(200.0, 10.0), crate::geom::vec2(-80.0, 0.0));
        }
        let after = h.get(Role::Button, "Far").rect;
        assert!(after.max.x <= 400.0 && after.min.x < before.min.x, "scrolled into view: {after:?}");
        let near = h.get(Role::Button, "Near").rect;
        h.scroll_at(near.center(), crate::geom::vec2(-80.0, 0.0));
        assert_eq!(h.get(Role::Button, "Near").rect, near, "content that fits stays");
    }
    use crate::ui::Ui;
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
        assert!(ctx.open_sections().is_empty(), "not opened or shut by the user");
        let id = ctx.memory.data.iter().find(|(_, d)| d.is::<super::OpenState>()).unwrap().0.0;
        let mut next = Context::default();
        next.restore_open_sections(&[(id, true)]);
        assert!(open(&mut next), "opened as kept");
        assert_eq!(next.open_sections(), vec![(id, true)]);
    }

    /// A section opened with a click, and a tree row with its arrow, is the user's choice at
    /// once: `open_sections` has it after the frame of the click (2026-12-03: only once drawn
    /// again).
    #[test]
    fn a_section_or_tree_row_opened_is_in_open_sections_at_once() {
        use crate::harness::Harness;
        let mut h = Harness::new(|ui| {
            ui.collapsing("Filters", false, |ui| ui.label("Inside"));
            ui.tree_node("src", "src", false, true, false, |ui| {
                ui.label("main.rs");
            });
        });
        let click = |h: &mut Harness<'_, ()>, p: Vec2| {
            h.hover_at(p);
            h.run(UiInput { pointer: Some(p), primary: ButtonState { down: true, pressed: true, released: false }, ..Default::default() });
            h.run(UiInput { pointer: Some(p), primary: ButtonState { down: false, pressed: false, released: true }, ..Default::default() });
        };
        let p = h.get(crate::Role::Button, "Filters").rect.center();
        click(&mut h, p);
        assert_eq!(h.ctx().open_sections().len(), 1, "the section, after the frame of the click");
        let row = h.get(crate::Role::TreeItem, "src").rect;
        // (Its arrow, before the row's label)
        let arrow_w = (h.ctx().theme.row_height - 2.0) * 0.8;
        click(&mut h, vec2(row.min.x - arrow_w * 0.5, row.center().y));
        assert_eq!(h.ctx().open_sections().len(), 2, "the tree row too");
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
    fn a_section_follows_how_the_app_opens_it_until_the_user_opens_or_shuts_it() {
        use crate::access::Role;
        let mut h = crate::harness::Harness::new_state(|ui, s: &mut (bool, bool)| {
            s.1 = ui.collapsing("Filters", s.0, |ui| ui.label("Inside")).open;
        }, (false, false));
        assert!(!h.state().1);
        h.state_mut().0 = true;
        h.step();
        assert!(h.state().1, "opened as the app now opens it");
        assert!(h.ctx().open_sections().is_empty());
        h.click(Role::Button, "Filters");
        assert!(!h.state().1);
        h.state_mut().0 = false;
        h.step();
        h.state_mut().0 = true;
        h.step();
        assert!(!h.state().1, "shut by the user");
        assert_eq!(h.ctx().open_sections().len(), 1);
    }

    /// A panel's title and a section's wider than what holds them end with "…" inside it (they ran on past it):
    /// no letter is drawn past the window's edge, a screen reader reads each whole, and the section's is its
    /// header's tooltip.
    #[test]
    fn a_panels_and_a_sections_title_wider_than_their_room_stay_inside_it() {
        use crate::access::Role;
        use crate::harness::Harness;
        use crate::paint::kind;
        const LONG: &str = "3b8e5d21-7c4f-4a90-b6e2-9d1f0a5c8e47.md in .taskproxy/pages";
        let mut h = Harness::new(|ui| {
            ui.panel(LONG, |ui| {
                ui.label("in it");
            });
            ui.collapsing(LONG, false, |ui| {
                ui.label("under it");
            });
            ui.collapsing("Short", false, |_| {});
        });
        h.set_size(vec2(160.0, 300.0)).step();
        let glyphs: Vec<[f32; 4]> = h.output().quads.iter().filter(|q| q.kind == kind::GLYPH).map(|q| q.rect).collect();
        assert!(glyphs.len() > 20, "the titles are drawn");
        assert!(glyphs.iter().all(|r| r[2] <= 160.5), "a letter past the window's edge");
        assert_eq!(h.get(Role::Region, LONG).description.as_deref(), Some(LONG), "the panel's whole title as its tooltip");
        assert_eq!(h.get(Role::Button, LONG).description.as_deref(), Some(LONG), "its whole text as its tooltip");
        assert_eq!(h.get(Role::Button, "Short").description, None, "one that fits is left whole");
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

    // (2026-12-03: its body's indent took an id from its UI only while open, so opening or
    // shutting it gave the widgets after it other ids, losing their state)
    #[test]
    fn widgets_after_a_collapsing_keep_their_ids_open_or_shut() {
        let mut h = crate::harness::Harness::new_state(
            |ui, s: &mut String| {
                ui.collapsing("Section", false, |ui| {
                    ui.label("Inside");
                });
                ui.text_edit(s, "After");
            },
            String::new(),
        );
        let after = |h: &crate::harness::Harness<String>| h.get(crate::access::Role::TextInput, "After").id;
        let shut = after(&h);
        h.click(crate::access::Role::Button, "Section");
        assert!(h.query(crate::access::Role::Label, "Inside").is_some(), "opened");
        assert_eq!(after(&h), shut, "the same id open");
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
        let (a, b) = ui.group(|ui| (ui.label("a").rect, ui.label("b").rect));
        let after = ui.cursor().y;
        assert!(b.min.y >= a.max.y && after > b.max.y, "what follows goes under all of it: {a:?} {b:?} {after}");
        assert!(after < b.max.y + 40.0, "and only under it, not far down: {b:?} {after}");
    }

    #[test]
    fn a_list_in_a_scroll_area_past_a_dialogs_window_brings_its_keyboard_row_into_the_window() {
        use crate::access::Role;
        use crate::input::Key;
        use crate::widgets::{ListOptions, Selection};
        // The area reaches below the window: the row moved to is brought into the window, not
        // only into the area
        let mut h = crate::harness::Harness::new_state(
            |ui, s: &mut (bool, Selection)| {
                let mut open = s.0;
                ui.dialog(&mut open, "Pick", |ui| {
                    ui.scroll_area("page", 1000.0, |ui| {
                        ui.virtual_list("files", ListOptions::new("Files", 80).height(2000.0), &mut s.1, |ui, row| {
                            ui.label(&format!("Row {}", row.index));
                        });
                    });
                });
                s.0 = open;
            },
            (true, Selection::new()),
        );
        h.set_size(vec2(800.0, 600.0));
        h.steps(3);
        let list = h.get(Role::ListBox, "Files").id;
        h.ctx().request_focus(list);
        h.press(Key::Home);
        for _ in 0..30 {
            h.press(Key::Down);
        }
        h.steps(10);
        assert_eq!(h.state().1.cursor(), Some(30));
        let row = h.query(Role::ListBoxOption, "Row 30").expect("the row moved to is drawn");
        assert!(row.rect.min.y >= -0.5 && row.rect.max.y <= 600.5, "in the window: {:?}", row.rect);
    }

    #[test]
    fn the_wheel_scrolls_areas_in_a_dialog_and_not_behind_it() {
        fn area(ui: &mut crate::Ui, name: &str, height: f32) {
            ui.scroll_area(name, height, |ui| {
                for i in 0..40 {
                    ui.label(&format!("{name} {i}"));
                }
            });
        }
        let mut h = crate::harness::Harness::new_state(
            |ui, open: &mut bool| {
                area(ui, "Behind", 150.0);
                ui.dialog(open, "Pick", |ui| area(ui, "Inside", 80.0));
            },
            true,
        );
        h.set_size(vec2(400.0, 700.0));
        h.step();
        let behind = h.get_label("Behind 0").rect;
        h.scroll_at(behind.center(), vec2(0.0, -200.0));
        assert!(!h.get_label("Behind 0").offscreen, "under the dialog's backdrop");
        let inside = h.get_label("Inside 0").rect;
        h.scroll_at(inside.center(), vec2(0.0, -200.0));
        assert!(h.get_label("Inside 0").offscreen);
        *h.state_mut() = false;
        h.step();
        h.scroll_at(behind.center(), vec2(0.0, -200.0));
        assert!(h.get_label("Behind 0").offscreen, "closed, the area behind it scrolls");
    }

    /// The app asking to bring a row into view behind an open modal dialog: nothing behind it
    /// scrolls, the area round the row nor any round that; closed, it does.
    #[test]
    fn a_scroll_request_behind_a_modal_dialog_scrolls_nothing() {
        let mut h = crate::harness::Harness::new_state(
            |ui, s: &mut (bool, bool)| {
                let ask = s.1;
                ui.scroll_area("outer", 200.0, |ui| {
                    ui.label("Before");
                    ui.scroll_area("inner", 120.0, |ui| {
                        for i in 0..40 {
                            let r = ui.label(&format!("Row {i}"));
                            if i == 30 && ask {
                                ui.scroll_to_rect(r.rect);
                            }
                        }
                    });
                    for i in 0..40 {
                        ui.label(&format!("After {i}"));
                    }
                });
                ui.dialog(&mut s.0, "Pick", |ui| ui.label("Inside"));
            },
            (true, false),
        );
        h.set_size(vec2(400.0, 700.0));
        h.step();
        h.state_mut().1 = true;
        h.steps(3);
        assert!(!h.get_label("Row 0").offscreen, "the area round the row didn't scroll");
        assert!(!h.get_label("Before").offscreen, "nor the one round that");
        assert!(h.get_label("Row 30").offscreen);
        h.state_mut().0 = false;
        h.steps(3);
        assert!(!h.get_label("Row 30").offscreen, "closed, it scrolls to the row");
    }

    /// Tab through buttons in a scroll area partly scrolled out of the one round it, and back:
    /// each focused button is brought all into sight, the inner area scrolling as far as it can
    /// and the outer one the rest. (The inner area scrolled by its own view's edges, past what
    /// could be seen of it, and kept every request, so the outer one never scrolled: Tab left
    /// the focused button cut off, then out of sight.)
    #[test]
    fn tab_brings_a_button_in_nested_scroll_areas_all_into_sight() {
        let mut h = crate::harness::Harness::new(|ui| {
            ui.scroll_area("outer", 400.0, |ui| {
                ui.allocate(vec2(10.0, 200.0));
                ui.scroll_area("inner", 300.0, |ui| {
                    for i in 0..20 {
                        ui.button(&format!("Button {i}"));
                    }
                });
                ui.allocate(vec2(10.0, 600.0));
            });
        });
        h.set_size(vec2(400.0, 600.0));
        let settle = |h: &mut crate::harness::Harness<()>| {
            for _ in 0..30 {
                if !h.step().needs_repaint {
                    return;
                }
            }
            panic!("still asking for frames 30 frames on");
        };
        settle(&mut h);
        let in_sight = |h: &crate::harness::Harness<()>, n: usize, what: &str| {
            let b = h.get(crate::access::Role::Button, &format!("Button {n}"));
            assert_eq!(h.focused().map(|f| f.id), Some(b.id), "{what}: button {n} isn't focused");
            let mut seen = Rect::from_min_size(vec2(0.0, 0.0), vec2(400.0, 600.0));
            for area in h.all(crate::access::Role::ScrollView) {
                seen = seen.intersect(&area.rect);
            }
            assert!(b.rect.min.y >= seen.min.y - 0.5 && b.rect.max.y <= seen.max.y + 0.5, "{what}: button {n} at {:?} isn't all in sight in {seen:?}", b.rect);
        };
        for n in 0..20 {
            h.press(crate::input::Key::Tab);
            settle(&mut h);
            in_sight(&h, n, "Tab");
        }
        for n in (0..19).rev() {
            h.shortcut(crate::input::Modifiers { shift: true, ..Default::default() }, crate::input::Key::Tab);
            settle(&mut h);
            in_sight(&h, n, "Shift+Tab");
        }
    }

    /// Shift+Tab from below an outer area to the last button of an inner area that is out of
    /// sight below the outer one's view: the inner area, with nothing of it in sight, still
    /// scrolls to the button against its own view, and the outer one shows it. (Nothing of the
    /// inner area in sight, the request was dropped, nothing scrolled, and focus was left out
    /// of sight.)
    #[test]
    fn shift_tab_reaches_a_button_in_an_inner_area_out_of_sight() {
        let mut h = crate::harness::Harness::new(|ui| {
            ui.button("Top");
            ui.scroll_area("outer", 200.0, |ui| {
                ui.allocate(vec2(10.0, 1000.0));
                ui.scroll_area("inner", 100.0, |ui| {
                    for i in 0..20 {
                        ui.button(&format!("b{i}"));
                    }
                });
                ui.allocate(vec2(10.0, 50.0));
            });
            ui.button("Bottom");
        });
        h.set_size(vec2(400.0, 400.0));
        h.steps(2);
        h.focus(crate::access::Role::Button, "Bottom");
        h.shortcut(crate::input::Modifiers { shift: true, ..Default::default() }, crate::input::Key::Tab);
        h.steps(4);
        let b = h.get(crate::access::Role::Button, "b19");
        assert_eq!(h.focused().map(|f| f.id), Some(b.id));
        assert!(!b.offscreen, "b19 at {:?} is out of sight", b.rect);
    }

    /// The app drops most of an area's content in the frame it asks for a row to be shown, the
    /// area scrolled to the end: the row is shown, though the content was drawn at the offset
    /// from before it shrank. (The shift was worked out from the offset clamped to the shorter
    /// content, off by the difference.)
    #[test]
    fn a_row_asked_for_as_the_content_shrinks_is_shown() {
        struct S {
            n: usize,
            ask: Option<usize>,
            view: Rect,
        }
        for target in [5usize, 3, 0] {
            let mut h = crate::harness::Harness::new_state(
                |ui, s: &mut S| {
                    ui.button("Top");
                    let top = ui.cursor().y;
                    s.view = Rect::from_min_max(vec2(0.0, top), vec2(400.0, top + 100.0));
                    ui.scroll_area("sa", 100.0, |ui| {
                        for i in 0..s.n {
                            let r = ui.button(&format!("b{i}"));
                            if s.ask == Some(i) {
                                ui.scroll_to_rect(r.rect);
                            }
                        }
                    });
                    s.ask = None;
                },
                S { n: 40, ask: None, view: Rect::NOTHING },
            );
            h.set_size(vec2(400.0, 400.0));
            h.steps(2);
            let c = h.state().view.center();
            h.scroll_at(c, vec2(0.0, -1.0e5));
            h.steps(2);
            assert!(!h.get(crate::access::Role::Button, "b39").offscreen, "scrolled to the end");
            h.state_mut().n = 6;
            h.state_mut().ask = Some(target);
            h.steps(3);
            let b = h.get(crate::access::Role::Button, &format!("b{target}"));
            assert!(!b.offscreen, "b{target} at {:?} is out of sight", b.rect);
        }
    }

    /// A request for a rect that isn't somewhere (y not a number, or infinite) scrolls nothing,
    /// neither the area it's made in nor the one round it. (One whose y wasn't a number scrolled
    /// the area round it by its whole view.)
    #[test]
    fn a_request_for_a_rect_that_isnt_somewhere_scrolls_nothing() {
        for r in [
            Rect::from_min_max(vec2(0.0, f32::NAN), vec2(10.0, f32::NAN)),
            Rect::from_min_max(vec2(f32::NAN, f32::NAN), vec2(f32::NAN, f32::NAN)),
            Rect::from_min_max(vec2(0.0, 10.0), vec2(10.0, f32::NAN)),
            Rect::from_min_max(vec2(0.0, f32::INFINITY), vec2(10.0, f32::INFINITY)),
            Rect::from_min_max(vec2(0.0, f32::NEG_INFINITY), vec2(10.0, f32::NEG_INFINITY)),
        ] {
            let mut h = crate::harness::Harness::new_state(
                |ui, ask: &mut Option<Rect>| {
                    ui.scroll_area("outer", 200.0, |ui| {
                        ui.allocate(vec2(10.0, 150.0));
                        ui.scroll_area("inner", 100.0, |ui| {
                            for i in 0..20 {
                                ui.button(&format!("b{i}"));
                            }
                            if let Some(r) = ask.take() {
                                ui.scroll_to_rect(r);
                            }
                        });
                        for i in 0..20 {
                            ui.button(&format!("o{i}"));
                        }
                    });
                },
                None,
            );
            h.set_size(vec2(400.0, 400.0));
            h.steps(2);
            let at = |h: &crate::harness::Harness<Option<Rect>>| (h.get(crate::access::Role::Button, "b0").rect.min.y, h.get(crate::access::Role::Button, "o0").rect.min.y);
            let before = at(&h);
            *h.state_mut() = Some(r);
            h.steps(3);
            assert_eq!(at(&h), before, "{r:?} scrolled");
        }
    }

    /// A screen reader shuts a section while keyboard focus is in it: focus goes to its header
    /// (never nowhere), and Tab goes on from there.
    #[test]
    fn shutting_a_section_with_focus_in_it_moves_focus_to_its_header() {
        use crate::access::{AccessAction, Role};
        let app = |ui: &mut Ui| {
            ui.button("Before");
            ui.collapsing("Section", true, |ui| {
                ui.button("Inner");
            });
            ui.button("After");
        };
        for action in [AccessAction::Collapse, AccessAction::Click] {
            let mut h = crate::harness::Harness::new(app);
            h.focus(Role::Button, "Inner");
            h.request(Role::Button, "Section", action.clone());
            h.steps(3);
            assert!(h.query(Role::Button, "Inner").is_none(), "shut");
            assert_eq!(h.focused().map(|f| f.label), Some("Section".to_string()), "{action:?}");
            h.press(crate::input::Key::Tab);
            assert_eq!(h.focused().map(|f| f.label), Some("After".to_string()));
        }
    }

    /// A section shut while focus is on a widget in it that isn't a Tab stop (an item of a
    /// context menu opened from a widget in it), by a screen reader or by the app: focus goes to
    /// its header, not nowhere.
    #[test]
    fn shutting_a_section_with_focus_in_a_menu_from_it_moves_focus_to_its_header() {
        use crate::access::{AccessAction, Role};
        use crate::input::{Key, Modifiers};
        let app = |ui: &mut Ui, shut: &mut bool| {
            ui.button("Before");
            ui.collapsing("Sec", !*shut, |ui| {
                let b = ui.button("Item");
                ui.context_menu(&b, |ui| {
                    ui.menu_item("Copy");
                    ui.menu_item("Paste");
                });
            });
            ui.button("After");
        };
        for by_app in [false, true] {
            let mut h = crate::harness::Harness::new_state(app, false);
            h.steps(2);
            h.focus(Role::Button, "Item");
            h.shortcut(Modifiers::SHIFT, Key::F10);
            h.steps(2);
            assert_eq!(h.focused().map(|f| f.label), Some("Copy".to_string()));
            if by_app {
                *h.state_mut() = true;
            } else {
                h.request(Role::Button, "Sec", AccessAction::Collapse);
            }
            h.steps(4);
            assert!(h.query(Role::Button, "Item").is_none(), "shut");
            assert_eq!(h.focused().map(|f| f.label), Some("Sec".to_string()), "by the app {by_app}");
        }
    }

    /// A scroll area filling the height left inside another is as tall as the outer one shows
    /// (not the million points its content goes down), so it scrolls its own content.
    /// A fitted scroll area is as tall as its content, up to its most, then scrolls; it follows its content as it
    /// grows and shrinks.
    #[test]
    fn a_fitted_scroll_area_is_as_tall_as_its_content_up_to_its_most() {
        let rows = std::rc::Rc::new(std::cell::Cell::new(3usize));
        let n = rows.clone();
        let mut h = crate::Harness::new(move |ui| {
            ui.scroll_area_fitted("fitted", 400.0, |ui| {
                for i in 0..n.get() {
                    ui.label(&format!("Row {i}"));
                }
            });
            ui.label("After");
        });
        h.set_size(vec2(400.0, 1000.0)).steps(3);
        let last = h.get_label("Row 2").rect;
        let after = h.get_label("After").rect;
        assert!(after.min.y >= last.max.y && after.min.y - last.max.y < 30.0, "just below its content: {last:?} {after:?}");
        rows.set(100);
        h.steps(3);
        let after = h.get_label("After").rect;
        assert!(after.min.y > 400.0 && after.min.y < 440.0, "no taller than its most: {after:?}");
        rows.set(1);
        h.steps(3);
        assert!(h.get_label("After").rect.min.y < 60.0, "shrinks with its content");
    }

    #[test]
    fn a_scroll_area_filling_another_scrolls_its_own_content() {
        let mut h = crate::harness::Harness::new(|ui| {
            ui.scroll_area("outer", 300.0, |ui| {
                ui.label("Before");
                ui.scroll_area("inner", f32::INFINITY, |ui| {
                    for i in 0..60 {
                        ui.label(&format!("Inner {i}"));
                    }
                });
            });
        });
        h.set_size(vec2(400.0, 600.0));
        h.step();
        let at = h.get_label("Inner 2").rect.center();
        h.scroll_at(at, vec2(0.0, -200.0));
        assert!(h.get_label("Inner 0").offscreen, "the inner area scrolled");
        assert!(!h.get_label("Before").offscreen, "and the outer one didn't");
    }

    /// A scroll area whose height isn't a number fills the height left, and scrolls.
    #[test]
    fn a_scroll_area_whose_height_isnt_a_number_fills_what_is_left() {
        let mut h = crate::harness::Harness::new(|ui| {
            ui.scroll_area("s", f32::NAN, |ui| {
                for i in 0..80 {
                    ui.label(&format!("Row {i}"));
                }
            });
        });
        h.set_size(vec2(400.0, 300.0));
        h.step();
        let at = h.get_label("Row 1").rect.center();
        h.scroll_at(at, vec2(0.0, -200.0));
        assert!(h.get_label("Row 0").offscreen, "scrolled");
    }

    /// A scroll area `height` tall (from the state) of `rows` rows, the state's `first` kept as
    /// where its content starts.
    struct Area {
        height: f32,
        first: f32,
    }

    fn area(rows: usize) -> crate::harness::Harness<'static, Area> {
        let mut h = crate::harness::Harness::new_state(move |ui, s: &mut Area| {
            ui.scroll_area("s", s.height, |ui| {
                s.first = ui.cursor().y;
                for i in 0..rows {
                    ui.label(&format!("Row {i}"));
                }
            });
        }, Area { height: 100.0, first: 0.0 });
        h.set_size(vec2(200.0, 600.0));
        h
    }

    /// A drag with the secondary button from `from` to `to`.
    fn right_drag<S>(h: &mut crate::harness::Harness<S>, from: Vec2, to: Vec2) {
        h.hover_at(from);
        h.run(UiInput { pointer: Some(from), secondary: ButtonState { down: true, pressed: true, released: false }, ..Default::default() });
        h.run(UiInput { pointer: Some(to), secondary: ButtonState { down: true, pressed: false, released: false }, ..Default::default() });
        h.run(UiInput { pointer: Some(to), secondary: ButtonState { down: false, pressed: false, released: true }, ..Default::default() });
        h.step();
    }

    /// The pointer can move in the frame the button is let go, with no held frame since the
    /// press: the thumb goes there too.
    #[test]
    fn a_thumb_let_go_in_the_frame_after_its_press_follows_the_move() {
        let mut h = area(200);
        h.hover_at(vec2(197.0, 5.0));
        h.run(UiInput { pointer: Some(vec2(197.0, 5.0)), primary: ButtonState { down: true, pressed: true, released: false }, ..Default::default() });
        h.run(UiInput { pointer: Some(vec2(197.0, 30.0)), primary: ButtonState { down: false, pressed: false, released: true }, ..Default::default() });
        h.step();
        assert!(h.state().first < 0.0, "scrolled: {}", h.state().first);
    }

    #[test]
    fn a_right_button_drag_on_a_scroll_areas_scrollbar_doesnt_scroll() {
        let mut h = area(200);
        h.scroll_at(vec2(50.0, 50.0), vec2(0.0, -500.0));
        let before = h.state().first;
        assert!(before < 0.0, "scrolled down");
        right_drag(&mut h, vec2(197.0, 50.0), vec2(197.0, 60.0));
        assert_eq!(h.state().first, before, "still where the wheel left it");
    }

    #[test]
    fn a_scroll_areas_thumb_keeps_up_with_the_pointer() {
        // The thumb at its least (20 of a 100 point track) over long content
        let mut h = area(1000);
        h.scroll_at(vec2(50.0, 50.0), vec2(0.0, -1.0e7));
        let end = h.state().first;
        h.scroll_at(vec2(50.0, 50.0), vec2(0.0, 1.0e7));
        assert_eq!(h.state().first, 0.0);
        // Dragged down the 80 points it moves in: at the end
        h.drag_at(vec2(197.0, 5.0), vec2(197.0, 85.0), 4);
        assert!((h.state().first - end).abs() < 1.0, "dragged the thumb to the bottom of its track: {} {end}", h.state().first);
    }

    #[test]
    fn a_scroll_area_shrunk_to_nothing_while_its_thumb_is_held_still_scrolls() {
        let mut h = area(200);
        h.drag_hold(vec2(197.0, 5.0), vec2(197.0, 30.0));
        assert!(h.state().first < 0.0, "dragged");
        // A pane collapsed while the thumb is held (back where it was pressed), then opened again
        h.state_mut().height = 0.0;
        h.hover_at(vec2(197.0, 5.0));
        h.release_at(vec2(197.0, 5.0));
        h.state_mut().height = 100.0;
        h.step();
        let at = h.state().first;
        assert!(at.is_finite(), "{at}");
        h.scroll_at(vec2(50.0, 50.0), vec2(0.0, -50.0));
        assert!(h.state().first < at, "and the wheel scrolls it: {} {at}", h.state().first);
    }

    /// A thumb held while the pointer leaves the window, then let go with no pointer (a release
    /// made up as the window loses focus), stays where it was dragged, not at the top.
    #[test]
    fn a_scroll_thumb_held_and_let_go_with_no_pointer_stays_where_it_was_dragged() {
        let mut ctx = Context::new();
        let mut time = 0.0;
        let mut frame = |pointer: Option<Vec2>, primary: ButtonState| {
            time += 0.05;
            let mut first = 0.0;
            ctx.run(UiInput { pointer, primary, time, ..Default::default() }, Rect::from_min_size(Vec2::ZERO, vec2(200.0, 600.0)), |ui| {
                ui.scroll_area("s", 100.0, |ui| {
                    first = ui.cursor().y;
                    for i in 0..200 {
                        ui.label(&format!("Row {i}"));
                    }
                });
            });
            first
        };
        let (held, up) = (ButtonState { down: true, pressed: false, released: false }, ButtonState::default());
        let thumb = vec2(197.0, 5.0);
        // (Each frame shows the content where the frame before left it)
        frame(Some(thumb), up);
        frame(Some(thumb), up);
        frame(Some(thumb), ButtonState { down: true, pressed: true, released: false });
        frame(Some(thumb + vec2(0.0, 30.0)), held);
        let dragged = frame(Some(thumb + vec2(0.0, 30.0)), held);
        assert!(dragged < -100.0, "dragged: {dragged}");
        frame(None, held);
        let gone = frame(None, ButtonState { down: false, pressed: false, released: true });
        assert!((gone - dragged).abs() < 0.1, "held with the pointer gone: {gone} {dragged}");
        let let_go = frame(None, up);
        assert!((let_go - dragged).abs() < 0.1, "let go with no pointer: {let_go} {dragged}");
    }
}

/// A scrollbar's thumb height for a view `h` tall showing content `content` tall: its share of the
/// track, at least 20 pixels, never taller than the track. (A view squeezed under 20 pixels, a
/// tool shrunk to its title, made `clamp(20.0, h)` panic: 2026-11-30, the screenshot run's
/// Creator.)
pub(crate) fn thumb_height(h: f32, content: f32) -> f32 {
    let h = h.max(0.0);
    (h * h / content.max(1.0)).max(20.0).min(h)
}

impl Ui<'_> {
    /// A scrollbar along `track` (down it, or across it when `across`) for content `content`
    /// long seen through a view as long as the track, scrolled to `offset`: the thumb drawn to
    /// scale, a press off the thumb centres it on the pointer, and a primary drag moves it with
    /// the pointer (`drag_start` keeps the offset its press left). Scroll areas, lists and
    /// tables all use this one, so their scrollbars behave alike. Leaves `offset` in range.
    pub(crate) fn scrollbar(&mut self, id: Id, track: Rect, across: bool, content: f64, offset: &mut f64, drag_start: &mut f64) -> Response {
        let theme = self.theme();
        let (normal, hovered) = (theme.scrollbar, theme.scrollbar_hovered);
        let along = |v: Vec2| if across { v.x } else { v.y };
        let (from, len, thick) = if across { (track.min.x, track.width(), track.height()) } else { (track.min.y, track.height(), track.width()) };
        let max = (content - len as f64).max(0.0);
        let thumb_len = thumb_height(len, content as f32);
        // (The room the thumb moves in: a drag across all of it scrolls the whole range)
        let room = (len - thumb_len).max(1.0) as f64;
        let thumb_at = |o: f64| {
            let at = from + ((len - thumb_len) as f64 * if max > 0.0 { (o / max).clamp(0.0, 1.0) } else { 0.0 }) as f32;
            if across { Rect::from_min_size(vec2(at, track.min.y), vec2(thumb_len, thick)) } else { Rect::from_min_size(vec2(track.min.x, at), vec2(thick, thumb_len)) }
        };
        let tr = self.interact(track, id, Sense::DRAG);
        // (A frame with no pointer, one that left the window or a release made up when the
        // window lost focus, has nowhere to move the thumb to: it stays where it was)
        let pointer = self.ctx.input.pointer;
        if tr.pressed {
            if let Some(p) = pointer
                && !thumb_at(*offset).contains(p) {
                    // Jump so the thumb centres on the pointer
                    *offset = (along(p) - from - thumb_len * 0.5) as f64 / room * max;
                }
            *drag_start = *offset;
        }
        // (Only a primary drag: its press set where it started. Let go too: the pointer can
        // move in the frame it's let go)
        if tr.primary_held()
            && let Some(p) = pointer {
                *offset = *drag_start + (along(p) - along(self.ctx.memory.drag_origin)) as f64 * max / room;
            }
        *offset = super::list::clamp_offset(*offset, max);
        if tr.hovered || tr.is_pointer_down {
            self.set_cursor_icon(CursorIcon::Default);
        }
        let c = if tr.hovered || tr.is_pointer_down { hovered } else { normal };
        self.paint_rect(thumb_at(*offset), c, thick * 0.5);
        tr
    }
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
