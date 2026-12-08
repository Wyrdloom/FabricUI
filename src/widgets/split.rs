//! Split panes: two panes side by side or one above the other, the splitter between them
//! dragged (or moved with the arrow keys) to share the room, its place remembered.

use crate::access::{AccessAction, Numeric, Role};
use crate::context::{Context, CursorIcon, Id};
use crate::geom::{Color, Rect, Vec2, vec2};
use crate::input::{InputEvent, Key};
use crate::ui::{Direction, Response, Sense, Ui, finite_or};
use std::hash::Hash;

/// A size the user set by dragging (a split pane's, a table column's width), kept by id. Until
/// the user sets it, it's the size its widget starts at, following that as the app changes it.
#[derive(Default, Clone, Copy)]
pub(crate) struct SizeState {
    /// The user set it (by dragging, the keys, a screen reader, or `restore_sizes`).
    pub user: bool,
    pub size: f32,
    /// The size when a drag began.
    pub drag_start: f32,
    /// The size its widget starts at, as last drawn (None: not drawn since it was restored).
    pub default: Option<f32>,
}

impl SizeState {
    /// Holds nothing its widget doesn't start with (never moved, or back where it started).
    pub(crate) fn at_rest(&self) -> bool {
        !self.user || self.default == Some(self.size)
    }

    /// The user set it to `size`.
    pub(crate) fn set(&mut self, size: f32) {
        (self.user, self.size) = (true, size);
    }
}

impl Context {
    /// Every split pane's and table column's size as the user left it (by id), for an app to
    /// keep between runs (see `restore_sizes`), as `open_sections` keeps sections.
    pub fn saved_sizes(&self) -> Vec<(u64, f32)> {
        let mut out: Vec<(u64, f32)> = self.memory.data.iter().filter_map(|(id, d)| d.downcast_ref::<SizeState>().filter(|s| s.user).map(|s| (id.0, s.size))).collect();
        out.sort_unstable_by_key(|s| s.0);
        out
    }

    /// Sets sizes as `saved_sizes` gave them (ids are the same from run to run: made from the
    /// panes' and tables' id sources). A size that isn't a finite number is left out.
    pub fn restore_sizes(&mut self, sizes: &[(u64, f32)]) {
        for &(id, size) in sizes {
            if !size.is_finite() {
                continue;
            }
            let st = self.state::<SizeState>(Id(id));
            st.set(size);
            st.drag_start = size;
        }
    }
}

impl Ui<'_> {
    /// The size the user set for `id`, or else `default` (this frame's: an app's default that
    /// changes is followed until the user sets one), or `default` when what's kept isn't a
    /// finite number. (A widget sets the size with `SizeState::set`; one it changed since this
    /// gave it out, not from `default`, is taken as the user's too.)
    pub(crate) fn kept_size(&mut self, id: Id, default: f32) -> f32 {
        let st = self.ctx.state::<SizeState>(id);
        if !st.user && st.default.is_some_and(|d| d != st.size) && st.size.is_finite() {
            st.user = true;
        }
        if !st.user || !st.size.is_finite() {
            (st.user, st.size, st.drag_start) = (false, default, default);
        }
        st.default = Some(default);
        st.size
    }
}

/// Which way a split's panes sit.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SplitDirection {
    /// Side by side, the splitter dragged left and right.
    Horizontal,
    /// One above the other, the splitter dragged up and down.
    Vertical,
}

/// How a split is laid out.
#[derive(Copy, Clone, Debug)]
pub struct SplitOptions<'a> {
    pub direction: SplitDirection,
    /// What the splitter is called, for a screen reader ("Files and editor").
    pub label: &'a str,
    /// The first pane's size (width or height, in points) until the user moves the splitter.
    pub initial: f32,
    /// The least each pane is given.
    pub min_first: f32,
    pub min_second: f32,
    /// The split's height; `f32::INFINITY` is down to the bottom of the UI it's in.
    pub height: f32,
    /// The pane a collapsing split shows while only one fits, until the user (or the app) shows the
    /// other: the second by default, as Web UI's split panes show their end pane.
    pub alone_first: SplitPane,
}

impl<'a> SplitOptions<'a> {
    /// Panes side by side, the first `initial` points wide.
    pub fn horizontal(label: &'a str, initial: f32) -> SplitOptions<'a> {
        SplitOptions { direction: SplitDirection::Horizontal, label, initial, min_first: 40.0, min_second: 40.0, height: f32::INFINITY, alone_first: SplitPane::Second }
    }

    /// Panes one above the other, the first `initial` points tall.
    pub fn vertical(label: &'a str, initial: f32) -> SplitOptions<'a> {
        SplitOptions { direction: SplitDirection::Vertical, ..SplitOptions::horizontal(label, initial) }
    }

    /// The least each pane is given.
    pub fn min(mut self, first: f32, second: f32) -> Self {
        self.min_first = first;
        self.min_second = second;
        self
    }

    /// The split `height` points tall.
    pub fn height(mut self, height: f32) -> Self {
        self.height = height;
        self
    }

    /// A collapsing split shows `pane` while only one fits, until another is chosen (an editor's
    /// text before its preview, say).
    pub fn alone_first(mut self, pane: SplitPane) -> Self {
        self.alone_first = pane;
        self
    }
}

/// What a split returns: its panes' results, and its splitter.
pub struct SplitResponse<A, B> {
    pub first: A,
    pub second: B,
    /// The splitter, as a widget.
    pub splitter: Response,
    /// The first pane's size now.
    pub size: f32,
    /// The user moved the splitter this frame.
    pub changed: bool,
}

/// Points the arrow keys move a splitter by (Shift: a tenth of that).
const KEY_STEP: f32 = 10.0;

/// `v`, when it's a finite number (a screen reader can send NaN or infinity).
pub(crate) fn finite(v: f32) -> Option<f32> {
    v.is_finite().then_some(v)
}

impl Ui<'_> {
    /// Two panes sharing the room left (the width available, and `options.height`), with a
    /// splitter between them that's dragged, or moved with the arrow keys when it has focus
    /// (Home and End: as far as it goes), to share it out. Neither pane is made smaller than
    /// its least. The first pane's size is kept under `id_source` (see `Context::saved_sizes`).
    pub fn split<A, B>(&mut self, id_source: impl Hash, options: SplitOptions, first: impl FnOnce(&mut Ui) -> A, second: impl FnOnce(&mut Ui) -> B) -> SplitResponse<A, B> {
        let theme = self.theme().clone();
        let id = self.make_id(("split", id_source));
        let horizontal = options.direction == SplitDirection::Horizontal;
        let start = self.cursor();
        let w = self.available_width();
        // (Down to the bottom of what's in view: in a scroll area, whose room goes on for a
        // million points, to the bottom of its view)
        let h = if options.height.is_infinite() { self.fill_height() } else { options.height }.max(0.0);
        let whole = Rect::from_min_size(start, vec2(w, h));
        let bar = theme.item_spacing.x.max(6.0);
        // (Least sizes that aren't finite numbers are none, and a first size that isn't is the
        // least: NaN would make the panes NaN every frame, with nothing to bring them back)
        // (And none less than nothing: 2026-12-03, a negative one let a pane be less than none)
        let (min_first, min_second) = (finite_or(options.min_first, 0.0).max(0.0), finite_or(options.min_second, 0.0).max(0.0));
        let room = if horizontal { w } else { h } - bar;
        let max = (room - min_second).max(min_first.min(room)).max(0.0);
        let min = min_first.min(max);
        // The size kept is the one the user chose; the window being smaller for a while only
        // squeezes it for as long
        let mut size = self.kept_size(id, finite(options.initial).unwrap_or(min)).clamp(min, max);
        let before = size;

        // The splitter: dragged, or moved with the keys while it has focus
        let sid = id.with("splitter");
        let along = |v: Vec2| if horizontal { v.x } else { v.y };
        let bar_rect = if horizontal { Rect::from_min_size(vec2(start.x + size, start.y), vec2(bar, h)) } else { Rect::from_min_size(vec2(start.x, start.y + size), vec2(w, bar)) };
        let mut r = self.interact(bar_rect, sid, Sense::DRAG_TAB);
        if r.pressed {
            self.ctx.state::<SizeState>(id).drag_start = size;
        }
        // (Let go too: the pointer can move in the frame it's let go)
        if r.primary_held()
            && let Some(p) = self.pointer() {
                let from = self.ctx.state::<SizeState>(id).drag_start;
                size = from + along(p) - along(self.ctx.memory.drag_origin);
            }
        if r.has_focus {
            let step = if self.modifiers().shift { KEY_STEP / 10.0 } else { KEY_STEP };
            let (less, more) = if horizontal { (Key::Left, Key::Right) } else { (Key::Up, Key::Down) };
            // (Each press in the order made: End then Left is a step back from the end. With Alt,
            // Ctrl or Command, the app's shortcuts)
            let m = self.modifiers();
            let plain = !(m.command || m.ctrl || m.alt);
            let ours = |e: &InputEvent| plain && matches!(e, InputEvent::Key(k) if [less, more, Key::Home, Key::End].contains(k));
            while let Some(InputEvent::Key(k)) = self.take_event(ours) {
                size = match k {
                    Key::Home => min,
                    Key::End => max,
                    _ if k == less => size - step,
                    _ => size + step,
                }
                .clamp(min, max);
            }
        }
        match self.take_access_request(sid, |a| matches!(a, AccessAction::Increment | AccessAction::Decrement | AccessAction::SetNumber(_) | AccessAction::SetValue(_))) {
            Some(AccessAction::Increment) => size += KEY_STEP,
            Some(AccessAction::Decrement) => size -= KEY_STEP,
            Some(AccessAction::SetNumber(v)) => size = finite(v as f32).unwrap_or(size),
            Some(AccessAction::SetValue(v)) => size = v.trim().parse().ok().and_then(finite).unwrap_or(size),
            _ => {}
        }
        size = size.clamp(min, max);
        let changed = size != before;
        if changed {
            self.ctx.state::<SizeState>(id).set(size);
        }
        r.changed = changed;
        if r.hovered || r.is_pointer_down {
            self.set_cursor_icon(if horizontal { CursorIcon::ResizeHorizontal } else { CursorIcon::ResizeVertical });
        }

        // The panes (where the splitter is now)
        let (a, b, bar_rect) = if horizontal {
            (Rect::from_min_size(start, vec2(size, h)), Rect::from_min_max(vec2(start.x + size + bar, start.y), whole.max), Rect::from_min_size(vec2(start.x + size, start.y), vec2(bar, h)))
        } else {
            (Rect::from_min_size(start, vec2(w, size)), Rect::from_min_max(vec2(start.x, start.y + size + bar), whole.max), Rect::from_min_size(vec2(start.x, start.y + size), vec2(w, bar)))
        };
        let first = {
            let mut child = self.child_ui_clipped(a, Direction::Vertical);
            child.id = id.with("first");
            first(&mut child)
        };
        let second = {
            let mut child = self.child_ui_clipped(b, Direction::Vertical);
            child.id = id.with("second");
            second(&mut child)
        };
        let c = if r.hovered || r.is_pointer_down || r.has_focus { theme.accent } else { theme.separator };
        let line = if horizontal { Rect::from_min_size(vec2(bar_rect.center().x - 1.0, bar_rect.min.y), vec2(2.0, h)) } else { Rect::from_min_size(vec2(bar_rect.min.x, bar_rect.center().y - 1.0), vec2(w, 2.0)) };
        self.paint_rect(line, c, 0.0);
        r.rect = bar_rect;
        let node = self.access(&r, Role::Splitter, options.label);
        node.rect = bar_rect;
        node.value = Some(format!("{}", size.round()));
        node.numeric = Some(Numeric { value: size as f64, min: Some(min as f64), max: Some(max as f64), step: Some(KEY_STEP as f64) });
        self.allocate(vec2(w, h));
        SplitResponse { first, second, splitter: r, size, changed }
    }
}

/// One of a split's two panes.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default)]
pub enum SplitPane {
    First,
    /// The second, which shows first when only one fits (as Web UI's split panes show the end
    /// pane).
    #[default]
    Second,
}

/// Which pane a collapsing split shows while only one fits, kept by id as the user left it.
#[derive(Default, Clone, Copy)]
pub(crate) struct ShownPane {
    /// None: the one the split's options show first.
    pub pane: Option<SplitPane>,
    /// Focus goes to the strip when it's next drawn (it was pressed from the keyboard).
    pub focus_strip: bool,
}

impl ShownPane {
    pub(crate) fn at_rest(&self) -> bool {
        self.pane.is_none()
    }
}

/// What a collapsing split returns: the result of each pane drawn (one is None while only the
/// other shows), and which shows alone (None: both, side by side).
pub struct CollapsingSplitResponse<A, B> {
    pub first: Option<A>,
    pub second: Option<B>,
    pub alone: Option<SplitPane>,
    /// The user moved the splitter, or switched panes, this frame.
    pub changed: bool,
}

impl Ui<'_> {
    /// `split`, but with only one pane at a time while the room is less than both panes' least
    /// (or always, with `single`), as Web UI's `webui-split-panes` does when narrow: the pane
    /// shown has a strip along its side next to where the other would be, named for the other
    /// pane (`labels`: the first's name, then the second's) and written along it, which shows
    /// that one instead. The pane shown is kept under `id_source` as the user left it; the
    /// second shows first, unless `options.alone_first` says the first.
    pub fn split_collapsing<A, B>(&mut self, id_source: impl Hash, options: SplitOptions, labels: (&str, &str), single: bool, first: impl FnOnce(&mut Ui) -> A, second: impl FnOnce(&mut Ui) -> B) -> CollapsingSplitResponse<A, B> {
        let id = self.make_id(("split", &id_source));
        let horizontal = options.direction == SplitDirection::Horizontal;
        let w = self.available_width();
        let h = if options.height.is_infinite() { self.fill_height() } else { options.height }.max(0.0);
        let bar = self.theme().item_spacing.x.max(6.0);
        let least = finite_or(options.min_first, 0.0).max(0.0) + finite_or(options.min_second, 0.0).max(0.0) + bar;
        let room = if horizontal { w } else { h };
        if !single && room >= least {
            let r = self.split(id_source, options, first, second);
            return CollapsingSplitResponse { first: Some(r.first), second: Some(r.second), alone: None, changed: r.changed };
        }
        let shown_id = id.with("shown");
        let mut shown = self.ctx.state::<ShownPane>(shown_id).pane.unwrap_or(options.alone_first);
        let theme = self.theme().clone();
        let start = self.cursor();
        let whole = Rect::from_min_size(start, vec2(w, h));
        // The strip: 2.5em across, beside where the other pane would be
        let across = (theme.text_size * 2.5).round();
        // (The pane shown and its strip, for each pane)
        let rects = |shown: SplitPane| match (horizontal, shown) {
            (true, SplitPane::First) => (Rect::from_min_size(start, vec2((w - across).max(0.0), h)), Rect::from_min_max(vec2((whole.max.x - across).max(start.x), start.y), whole.max)),
            (true, SplitPane::Second) => (Rect::from_min_max(vec2((start.x + across).min(whole.max.x), start.y), whole.max), Rect::from_min_size(start, vec2(across.min(w), h))),
            (false, SplitPane::First) => (Rect::from_min_size(start, vec2(w, (h - across).max(0.0))), Rect::from_min_max(vec2(start.x, (whole.max.y - across).max(start.y)), whole.max)),
            (false, SplitPane::Second) => (Rect::from_min_max(vec2(start.x, (start.y + across).min(whole.max.y)), whole.max), Rect::from_min_size(start, vec2(w, across.min(h)))),
        };
        let strip = rects(shown).1;
        let other = if shown == SplitPane::First { SplitPane::Second } else { SplitPane::First };
        let label = if other == SplitPane::First { labels.0 } else { labels.1 };
        let sid = id.with(("strip", other == SplitPane::First));
        if std::mem::take(&mut self.ctx.state::<ShownPane>(shown_id).focus_strip) {
            self.ctx.request_focus_visible(sid);
        }
        let r = self.interact(strip, sid, Sense::CLICK);
        let bg = theme.panel_bg.lerp(theme.text, if r.hovered || r.has_focus || r.is_pointer_down { 0.18 } else { 0.08 });
        self.paint_rect(strip, bg, 0.0);
        if r.hovered && r.enabled {
            self.set_cursor_icon(CursorIcon::PointingHand);
        }
        // A chevron toward where the other pane comes from, then its name along the strip
        let em = theme.text_size;
        let pad = (em * 0.75).round();
        let icon = em;
        let towards: u8 = match (horizontal, other) {
            (true, SplitPane::Second) => 2,
            (true, SplitPane::First) => 0,
            (false, SplitPane::Second) => 1,
            (false, SplitPane::First) => 3,
        };
        let ink = theme.text;
        if horizontal {
            let c = vec2(strip.center().x, strip.min.y + pad + icon / 2.0);
            self.paint_chevron(c, icon, ink, towards);
            let text_room = (strip.height() - pad * 2.0 - icon - em * 0.5).max(0.0);
            let (g, _) = self.layout_text_fitted(label, theme.text_size, text_room);
            // Written down the strip (turned a quarter clockwise round its top left)
            let pos = vec2(strip.center().x + g.size.y / 2.0, strip.min.y + pad + icon + em * 0.5);
            self.paint_galley_turned(pos, &g, ink, std::f32::consts::FRAC_PI_2);
        } else {
            let c = vec2(strip.min.x + pad + icon / 2.0, strip.center().y);
            self.paint_chevron(c, icon, ink, towards);
            let text_room = (strip.width() - pad * 2.0 - icon - em * 0.5).max(0.0);
            let (g, _) = self.layout_text_fitted(label, theme.text_size, text_room);
            self.paint_galley(vec2(strip.min.x + pad + icon + em * 0.5, strip.center().y - g.size.y / 2.0), &g, ink);
        }
        let node = self.access(&r, Role::Button, label);
        node.rect = strip;
        let mut changed = false;
        if r.clicked {
            shown = other;
            changed = true;
            // Focus goes to the strip that brings this pane back, as Web UI's does
            *self.ctx.state::<ShownPane>(shown_id) = ShownPane { pane: Some(shown), focus_strip: r.has_focus };
        }
        let (mut a, mut b) = (None, None);
        // (The pane as it is now, switched this frame or not)
        let pane = rects(shown).0;
        {
            let mut child = self.child_ui_clipped(pane, Direction::Vertical);
            if shown == SplitPane::First {
                child.id = id.with("first");
                a = Some(first(&mut child));
            } else {
                child.id = id.with("second");
                b = Some(second(&mut child));
            }
        }
        self.allocate(vec2(w, h));
        CollapsingSplitResponse { first: a, second: b, alone: Some(shown), changed }
    }

    /// Shows `pane` of the collapsing split under `id_source` while only one of its panes fits.
    pub fn show_split_pane(&mut self, id_source: impl Hash, pane: SplitPane) {
        let id = self.make_id(("split", id_source)).with("shown");
        self.ctx.state::<ShownPane>(id).pane = Some(pane);
    }

    /// A chevron `size` across centred on `c`, pointing right (0), down (1), left (2) or up (3).
    fn paint_chevron(&mut self, c: Vec2, size: f32, color: Color, dir: u8) {
        let (half, thick) = (size * 0.25, (size * 0.12).max(1.5));
        // Pointing right: from top left to the point to bottom left
        let pts = [vec2(-half, -half * 2.0), vec2(half, 0.0), vec2(-half, half * 2.0)];
        let turn = |v: Vec2| match dir {
            1 => vec2(-v.y, v.x),
            2 => vec2(-v.x, v.y),
            3 => vec2(v.y, -v.x),
            _ => v,
        };
        for pair in pts.windows(2) {
            let (p, q) = (c + turn(pair[0]), c + turn(pair[1]));
            let d = q - p;
            let len = d.length().max(0.001);
            let n = vec2(-d.y / len, d.x / len) * (thick / 2.0);
            self.paint_corners([p + n, q + n, q - n, p - n], color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::Harness;

    fn app(dir: SplitDirection) -> Harness<'static, f32> {
        Harness::new_state(
            move |ui, size: &mut f32| {
                let opts = match dir {
                    SplitDirection::Horizontal => SplitOptions::horizontal("Files and editor", 200.0),
                    SplitDirection::Vertical => SplitOptions::vertical("Files and editor", 200.0),
                }
                .min(100.0, 150.0)
                .height(500.0);
                let r = ui.split("main", opts, |ui| ui.label("Files"), |ui| ui.label("Editor"));
                *size = r.size;
            },
            0.0,
        )
    }

    #[test]
    fn the_splitter_is_dragged_and_kept_within_the_least_sizes() {
        for dir in [SplitDirection::Horizontal, SplitDirection::Vertical] {
            let mut h = app(dir);
            assert_eq!(*h.state(), 200.0);
            h.get(Role::Label, "Files");
            h.get(Role::Label, "Editor");
            let by = if dir == SplitDirection::Horizontal { vec2(80.0, 0.0) } else { vec2(0.0, 80.0) };
            h.drag(Role::Splitter, "Files and editor", by);
            assert_eq!(*h.state(), 280.0, "{dir:?}");
            h.drag(Role::Splitter, "Files and editor", by * -10.0);
            assert_eq!(*h.state(), 100.0, "no smaller than the first pane's least");
            h.drag(Role::Splitter, "Files and editor", by * 20.0);
            let room = if dir == SplitDirection::Horizontal { 800.0 } else { 500.0 };
            let bar = h.ctx().theme.item_spacing.x.max(6.0);
            assert_eq!(*h.state(), room - bar - 150.0, "the second pane keeps its least");
            let node = h.get(Role::Splitter, "Files and editor");
            assert_eq!(node.numeric.unwrap().value, *h.state() as f64);
        }
    }

    /// The pointer can move in the frame the button is let go, with no held frame since the
    /// press: the splitter goes there too.
    #[test]
    fn a_splitter_let_go_in_the_frame_after_its_press_follows_the_move() {
        let mut h = app(SplitDirection::Horizontal);
        let quick = |h: &mut Harness<_>, from: crate::geom::Vec2, to: crate::geom::Vec2| {
            use crate::input::{ButtonState, UiInput};
            h.hover_at(from);
            h.run(UiInput { pointer: Some(from), primary: ButtonState { down: true, pressed: true, released: false }, ..Default::default() });
            h.run(UiInput { pointer: Some(to), primary: ButtonState { down: false, pressed: false, released: true }, ..Default::default() });
            h.step();
        };
        let at = h.get(Role::Splitter, "Files and editor").rect.center();
        quick(&mut h, at, at + vec2(80.0, 0.0));
        assert_eq!(*h.state(), 280.0);
    }

    #[test]
    fn the_arrow_keys_move_a_focused_splitter() {
        let mut h = app(SplitDirection::Horizontal);
        h.press(Key::Tab);
        assert_eq!(h.focused().map(|n| n.role), Some(Role::Splitter));
        h.press(Key::Right).press(Key::Right);
        assert_eq!(*h.state(), 220.0);
        h.press(Key::Left);
        assert_eq!(*h.state(), 210.0);
        h.press(Key::Home);
        assert_eq!(*h.state(), 100.0);
        h.request(Role::Splitter, "Files and editor", AccessAction::SetNumber(321.0));
        assert_eq!(*h.state(), 321.0);
        let mut v = app(SplitDirection::Vertical);
        v.press(Key::Tab).press(Key::Down);
        assert_eq!(*v.state(), 210.0, "up and down for panes one above the other");
    }

    #[test]
    fn sizes_are_kept_and_restored() {
        let mut h = app(SplitDirection::Horizontal);
        h.press(Key::Tab).press(Key::Right);
        let saved = h.ctx().saved_sizes();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].1, 210.0);
        let mut next = app(SplitDirection::Horizontal);
        next.ctx().restore_sizes(&saved);
        next.step();
        assert_eq!(*next.state(), 210.0);
    }

    #[test]
    fn sizes_that_are_not_numbers_are_refused() {
        let mut h = app(SplitDirection::Horizontal);
        for v in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            h.request(Role::Splitter, "Files and editor", AccessAction::SetNumber(v));
            assert_eq!(*h.state(), 200.0, "{v}");
        }
        for v in ["NaN", "inf", "-inf"] {
            h.request(Role::Splitter, "Files and editor", AccessAction::SetValue(v.into()));
            assert_eq!(*h.state(), 200.0, "{v}");
        }
        assert!(h.ctx().saved_sizes().is_empty(), "nothing set");
        h.request(Role::Splitter, "Files and editor", AccessAction::SetValue("250".into()));
        assert_eq!(*h.state(), 250.0, "a number still is");
        let id = h.ctx().saved_sizes()[0].0;
        h.ctx().restore_sizes(&[(id, f32::NAN)]);
        h.step();
        assert_eq!(*h.state(), 250.0, "a saved NaN isn't restored");
        assert_eq!(h.ctx().saved_sizes()[0].1, 250.0);
    }

    #[test]
    fn a_smaller_window_for_a_while_keeps_the_size_chosen() {
        let mut h = app(SplitDirection::Horizontal);
        h.drag(Role::Splitter, "Files and editor", vec2(300.0, 0.0));
        assert_eq!(*h.state(), 500.0);
        h.set_size(vec2(400.0, 600.0));
        assert!(*h.state() < 500.0, "squeezed to fit");
        h.set_size(vec2(800.0, 600.0));
        assert_eq!(*h.state(), 500.0, "back to where it was put");
        assert_eq!(h.ctx().saved_sizes()[0].1, 500.0);
    }

    #[test]
    fn the_splitter_shows_it_can_be_dragged() {
        let mut h = app(SplitDirection::Vertical);
        h.hover(Role::Splitter, "Files and editor");
        assert_eq!(h.output().cursor, CursorIcon::ResizeVertical);
    }

    #[test]
    fn sizes_given_that_are_not_numbers_are_the_least() {
        for (initial, least) in [(f32::NAN, 100.0), (f32::INFINITY, 100.0), (200.0, f32::NAN), (f32::NAN, f32::INFINITY)] {
            let mut h = Harness::new_state(
                move |ui, size: &mut f32| {
                    let opts = SplitOptions::horizontal("Panes", initial).min(least, least).height(100.0);
                    *size = ui.split("s", opts, |ui| ui.label("A"), |ui| ui.label("B")).size;
                },
                0.0,
            );
            h.step();
            let s = *h.state();
            assert!(s.is_finite(), "{initial} {least}: {s}");
            let r = h.get(Role::Label, "B").rect;
            assert!(r.min.x.is_finite() && r.max.x.is_finite(), "{initial} {least}: {r:?}");
            h.drag(Role::Splitter, "Panes", vec2(30.0, 0.0));
            assert!(h.state().is_finite() && *h.state() != s, "dragged: {}", h.state());
        }
    }


    #[test]
    fn a_split_to_the_bottom_in_a_scroll_area_fills_its_view() {
        let mut h = Harness::new(|ui| {
            ui.scroll_area("s", 100.0, |ui| {
                ui.split("v", SplitOptions::vertical("Panes", 20.0).min(10.0, 10.0), |ui| ui.label("Top"), |ui| ui.label("Bottom"));
            });
        });
        h.press(Key::Tab).press(Key::End);
        let max = h.get(Role::Splitter, "Panes").numeric.unwrap().max.unwrap();
        assert!(max < 100.0, "as far as the view lets it go: {max}");
        assert!(!h.get(Role::Label, "Bottom").offscreen, "the second pane still in view");
    }

    /// A split whose first pane starts at the state's width.
    fn given(initial: f32) -> Harness<'static, (f32, f32)> {
        Harness::new_state(
            |ui, s: &mut (f32, f32)| {
                s.1 = ui.split("pane", SplitOptions::horizontal("Pane", s.0).height(100.0), |ui| ui.label("A"), |ui| ui.label("B")).size;
            },
            (initial, 0.0),
        )
    }

    #[test]
    fn the_size_the_app_gives_is_followed_until_the_user_moves_the_splitter() {
        let mut h = given(100.0);
        h.step();
        assert_eq!(h.state().1, 100.0);
        h.state_mut().0 = 300.0;
        h.step();
        assert_eq!(h.state().1, 300.0, "the app's new size");
        assert!(h.ctx().saved_sizes().is_empty(), "nothing the user chose");
        assert!(h.ctx().memory.data.values().all(|v| v.downcast_ref::<SizeState>().is_none_or(|s| s.at_rest())), "nothing kept");
        // Moved: the user's size stays, whatever the app gives
        h.press(Key::Tab).press(Key::Right);
        assert_eq!(h.state().1, 310.0);
        h.state_mut().0 = 150.0;
        h.step();
        assert_eq!(h.state().1, 310.0, "the user's size");
        assert_eq!(h.ctx().saved_sizes().len(), 1);
        // Restored sizes are the user's too
        let saved = h.ctx().saved_sizes();
        let mut next = given(120.0);
        next.ctx().restore_sizes(&saved);
        next.step();
        next.state_mut().0 = 140.0;
        next.step();
        assert_eq!(next.state().1, 310.0);
    }

    #[test]
    fn a_size_its_widget_set_is_taken_as_the_users() {
        // (A table column, which sets its width itself as it's dragged)
        let mut h = Harness::new_state(
            |ui, s: &mut (f32, f32, bool)| {
                let id = Id(7);
                s.1 = ui.kept_size(id, s.0);
                if std::mem::take(&mut s.2) {
                    ui.ctx.state::<SizeState>(id).size = 250.0;
                }
            },
            (100.0, 0.0, false),
        );
        h.step();
        h.state_mut().0 = 120.0;
        h.step();
        assert_eq!(h.state().1, 120.0);
        h.state_mut().2 = true;
        h.step();
        h.state_mut().0 = 140.0;
        h.step();
        assert_eq!(h.state().1, 250.0);
        assert_eq!(h.ctx().saved_sizes(), [(7, 250.0)]);
    }

    #[test]
    fn keys_in_one_frame_move_the_splitter_in_the_order_pressed() {
        use crate::input::{InputEvent, Modifiers};
        let run = |keys: &[Key], together: bool, whole: bool| {
            let mut h = app(SplitDirection::Horizontal);
            h.press(Key::Tab);
            assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("Files and editor"));
            if together {
                h.ctx().whole_input = whole;
                h.events(keys.iter().map(|&k| InputEvent::Key(k)).collect(), Modifiers::NONE);
            } else {
                for &k in keys {
                    h.press(k);
                }
            }
            h.steps(2);
            *h.state()
        };
        // End then Left: a step back from the end (not from wherever Left left it); steps
        // past an end stay at it, so Home then Left then Right is a step from the start
        for keys in [[Key::End, Key::Left].as_slice(), &[Key::Home, Key::Left, Key::Right], &[Key::Right, Key::Home], &[Key::Left, Key::End, Key::Left]] {
            let apart = run(keys, false, false);
            assert_eq!(run(keys, true, false), apart, "{keys:?}");
            assert_eq!(run(keys, true, true), apart, "{keys:?} all in one frame");
        }
    }

    /// A pane collapsed to nothing is passed over by Tab, inside a scroll area as outside one,
    /// across or down, and a scroll area in it too: its widgets can't be seen, and no scroll
    /// area can bring them into sight. (Inside a scroll area, only being beside the area's view
    /// counted, so Tab reached a button no one could see.)
    #[test]
    fn tab_passes_over_a_pane_collapsed_to_nothing() {
        #[derive(Clone, Copy)]
        struct S {
            dir: SplitDirection,
            scrolled: bool,
            area_in_pane: bool,
        }
        fn body(ui: &mut Ui, s: S) {
            let opts = match s.dir {
                SplitDirection::Horizontal => SplitOptions::horizontal("Panes", 0.0),
                SplitDirection::Vertical => SplitOptions::vertical("Panes", 0.0),
            }
            .min(0.0, 0.0)
            .height(100.0);
            ui.split(
                "s",
                opts,
                |ui| {
                    if s.area_in_pane {
                        ui.scroll_area("in", 80.0, |ui| ui.button("Hidden"));
                    } else {
                        ui.button("Hidden");
                    }
                },
                |ui| ui.button("Shown"),
            );
        }
        for dir in [SplitDirection::Horizontal, SplitDirection::Vertical] {
            for scrolled in [false, true] {
                for area_in_pane in [false, true] {
                    let s = S { dir, scrolled, area_in_pane };
                    let mut h = Harness::new_state(
                        |ui, s: &mut S| {
                            let s = *s;
                            ui.button("Before");
                            if s.scrolled {
                                ui.scroll_area("sa", 200.0, |ui| body(ui, s));
                            } else {
                                body(ui, s);
                            }
                            ui.button("After");
                        },
                        s,
                    );
                    h.set_size(crate::geom::vec2(400.0, 400.0));
                    h.steps(2);
                    h.focus(Role::Button, "Before");
                    let mut seen = Vec::new();
                    for _ in 0..3 {
                        h.press(Key::Tab);
                        seen.push(h.focused().map(|n| n.label).unwrap_or_default());
                    }
                    assert_eq!(seen, ["Panes", "Shown", "After"], "{dir:?}, in a scroll area: {scrolled}, a scroll area in the pane: {area_in_pane}");
                }
            }
        }
    }

    /// A collapsing split of panes at least 320 points each, as wide as the state says (and
    /// one at a time when it says so).
    fn collapsing() -> Harness<'static, (f32, bool, Option<SplitPane>)> {
        Harness::new_state(
            |ui, s: &mut (f32, bool, Option<SplitPane>)| {
                let opts = SplitOptions::horizontal("Script and terminal", 320.0).min(320.0, 320.0).height(300.0);
                let mut inner = ui.child_ui(Rect::from_min_size(ui.cursor(), vec2(s.0, 300.0)), Direction::Vertical);
                s.2 = inner.split_collapsing("term", opts, ("Script", "Terminal"), s.1, |ui| ui.button("Run"), |ui| ui.button("Stop")).alone;
            },
            (500.0, false, None),
        )
    }

    #[test]
    fn a_split_too_narrow_for_both_panes_shows_one_with_a_strip_that_shows_the_other() {
        let mut h = collapsing();
        h.step();
        assert_eq!(h.state().2, Some(SplitPane::Second), "the second first");
        assert!(h.query(Role::Button, "Stop").is_some() && h.query(Role::Button, "Run").is_none());
        assert!(h.query(Role::Splitter, "Script and terminal").is_none(), "no splitter for one pane");
        h.click(Role::Button, "Script").step();
        assert_eq!(h.state().2, Some(SplitPane::First));
        assert!(h.query(Role::Button, "Run").is_some() && h.query(Role::Button, "Stop").is_none());
        // The strip on the first pane brings back the second
        h.click(Role::Button, "Terminal").step();
        assert_eq!(h.state().2, Some(SplitPane::Second));
        // Wide enough: both, with the splitter between
        h.state_mut().0 = 700.0;
        h.steps(2);
        assert_eq!(h.state().2, None);
        assert!(h.query(Role::Button, "Run").is_some() && h.query(Role::Button, "Stop").is_some());
        assert!(h.query(Role::Button, "Script").is_none() && h.query(Role::Splitter, "Script and terminal").is_some());
        // One at a time, whatever the room, when asked
        h.state_mut().1 = true;
        h.steps(2);
        assert_eq!(h.state().2, Some(SplitPane::Second));
        assert!(h.query(Role::Button, "Script").is_some());
    }

    #[test]
    fn a_strip_is_pressed_from_the_keyboard_and_focus_goes_to_the_strip_that_comes_back() {
        let mut h = collapsing();
        h.steps(2);
        h.focus(Role::Button, "Script");
        h.press(Key::Enter).step();
        assert_eq!(h.state().2, Some(SplitPane::First));
        assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("Terminal"));
        h.press(Key::Space).step();
        assert_eq!(h.state().2, Some(SplitPane::Second));
    }

    #[test]
    fn the_pane_an_app_shows_is_shown() {
        let mut h = Harness::new_state(
            |ui, s: &mut (bool, Option<SplitPane>)| {
                if std::mem::take(&mut s.0) {
                    ui.show_split_pane("v", SplitPane::First);
                }
                let opts = SplitOptions::vertical("Panes", 100.0).min(400.0, 400.0).height(300.0);
                s.1 = ui.split_collapsing("v", opts, ("Top", "Bottom"), false, |ui| ui.label("A"), |ui| ui.label("B")).alone;
            },
            (false, None),
        );
        h.step();
        assert_eq!(h.state().1, Some(SplitPane::Second));
        h.state_mut().0 = true;
        h.steps(2);
        assert_eq!(h.state().1, Some(SplitPane::First));
        assert!(h.query(Role::Label, "A").is_some() && h.query(Role::Button, "Bottom").is_some());
    }

    /// A split told to show its first pane alone shows it while only one fits, until the other
    /// is chosen; that choice is kept.
    #[test]
    fn a_split_can_show_its_first_pane_while_only_one_fits() {
        let mut h = Harness::new_state(
            |ui, alone: &mut Option<SplitPane>| {
                let opts = SplitOptions::horizontal("Text and preview", 200.0).min(300.0, 300.0).height(200.0).alone_first(SplitPane::First);
                *alone = ui.split_collapsing("editor", opts, ("Text", "Preview"), false, |ui| ui.label("Typed"), |ui| ui.label("Drawn")).alone;
            },
            None,
        );
        h.set_size(vec2(400.0, 300.0)).step();
        assert_eq!(*h.state(), Some(SplitPane::First));
        assert!(h.query(Role::Label, "Typed").is_some() && h.query(Role::Label, "Drawn").is_none());
        h.click(Role::Button, "Preview").step();
        assert_eq!(*h.state(), Some(SplitPane::Second));
        h.steps(2);
        assert_eq!(*h.state(), Some(SplitPane::Second), "the choice kept");
    }

    /// Least sizes below nothing are none: Home and End keep both panes at least none
    /// (2026-12-03: a negative least let a pane be less than none).
    #[test]
    fn negative_least_sizes_are_none() {
        let mut h = Harness::new_state(
            |ui, size: &mut f32| {
                let opts = SplitOptions::horizontal("Panes", 200.0).min(-50.0, -70.0).height(300.0);
                *size = ui.split("main", opts, |ui| ui.label("A"), |ui| ui.label("B")).size;
            },
            0.0,
        );
        h.press(Key::Tab).press(Key::Home);
        assert_eq!(*h.state(), 0.0);
        h.press(Key::End);
        let bar = h.ctx().theme.item_spacing.x.max(6.0);
        assert_eq!(*h.state(), 800.0 - bar, "the second pane no less than none");
    }
}
