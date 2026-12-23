//! Drag and drop within a window: a widget is dragged carrying a payload of any type, drawn
//! following the pointer, and dropped on a target that takes that type (items between lists,
//! a file onto a folder). Escape cancels a drag.
//!
//! From the keyboard (and so with a screen reader), Ctrl+Shift+Space (Command+Shift+Space on
//! macOS) on the focused widget picks it up; Tab or the arrow keys move it from one place that
//! takes it to the next, Enter, Space or Ctrl+Shift+Space again drop it there, and Escape puts
//! it back. A screen reader is told what's picked up and which place it's over.

use crate::context::{Context, CursorIcon, Id};
use crate::geom::{Rect, vec2};
use crate::input::{InputEvent, Key};
use crate::paint::LayerId;
use crate::ui::{DRAG_THRESHOLD, Response, Ui};
use std::any::Any;

/// Where the drag in progress is kept, in the context's memory.
const DND: Id = Id(0x00fa_b51c_d4a6_0001);

/// The drag in progress.
#[derive(Default)]
pub(crate) struct DragState {
    /// The widget being dragged and what it carries.
    source: Option<Id>,
    payload: Option<Box<dyn Any + Send>>,
    /// What's drawn following the pointer: the widget's label.
    label: String,
    /// A drag was cancelled (Escape) with the button still held: none starts again until it's
    /// let go.
    cancelled: bool,
    /// What follows the pointer was drawn this frame by the app (`Ui::drag_ghost`), in place
    /// of the label.
    ghost_drawn: bool,
    /// Picked up from the keyboard: moved among the places that take it with the keys, the
    /// button never held.
    keyboard: bool,
    /// Where it was picked up from (what's dragged is drawn there until it's over a place).
    from: Rect,
    /// Picked up from the keyboard: the place it's over, by its order among those drawn, and
    /// how many places took it last frame and this one, in the order drawn.
    at: usize,
    places_before: usize,
    places: Vec<Rect>,
    /// Dropped from the keyboard this frame.
    drop_now: bool,
    /// How big what the app drew following the pointer (`Ui::drag_ghost`) was last frame, whole (what in it was
    /// narrowed to fit the room counted): it's placed where that fits in the window.
    ghost_size: crate::geom::Vec2,
    /// The files it is to other apps, once dragged past the window's edge (`Ui::drag_files_out`).
    files: Vec<std::path::PathBuf>,
}

/// Where what follows the pointer at `p`, `size` big, goes: below it and to its right, moved left and up as far as
/// it takes to stay in `window`, never past its left or top.
fn ghost_at(p: crate::geom::Vec2, size: crate::geom::Vec2, window: Rect) -> crate::geom::Vec2 {
    let at = p + vec2(12.0, 8.0);
    vec2(at.x.min(window.max.x - size.x).max(window.min.x), at.y.min(window.max.y - size.y).max(window.min.y))
}

/// Where what's dragged from the keyboard is drawn: over the place it's over, or where it was
/// picked up from.
fn keyboard_point(st: &DragState) -> crate::geom::Vec2 {
    let r = st.places.get(st.at).copied().unwrap_or(st.from);
    r.min + (r.size() * 0.5)
}

fn drag(ctx: &mut Context) -> &mut DragState {
    ctx.state::<DragState>(DND)
}

/// At a frame's start: Escape cancels a drag (before anything else takes it, a dialog
/// closing, say), and a drag whose button went up unseen is over.
pub(crate) fn begin_frame(ctx: &mut Context) {
    let primary = ctx.input.primary;
    let dragging = ctx.memory.data.get(&DND).and_then(|d| d.downcast_ref::<DragState>()).is_some_and(|d| d.source.is_some() || d.cancelled);
    if !dragging {
        return;
    }
    let escape = ctx.input.events.iter().position(|e| *e == InputEvent::Key(Key::Escape)); // input gate: exempt
    // A modal dialog open that the dragged widget isn't in (one opened during the drag): the
    // drag is cancelled, as `interact`'s drags end, so nothing from behind it is dropped in it
    let modal = ctx.memory.modal_scope_prev;
    let mem = &ctx.memory;
    let behind = |source: Id| modal.is_some_and(|m| !mem.in_scope(source, m));
    let cut_off = ctx.memory.data.get(&DND).and_then(|d| d.downcast_ref::<DragState>()).and_then(|d| d.source).is_some_and(behind);
    let st = drag(ctx);
    if st.keyboard && st.source.is_some() {
        keyboard_keys(ctx, escape, cut_off);
        return;
    }
    if !primary.down && !primary.released {
        *st = DragState::default();
    } else if cut_off {
        *st = DragState { cancelled: true, ..Default::default() };
    } else if let (Some(i), Some(_)) = (escape, st.source) {
        *st = DragState { cancelled: true, ..Default::default() };
        // (Before any UI, outside the input gate: a drag can't start behind a modal dialog)
        ctx.input.events.remove(i); // input gate: exempt
    }
}

/// A drag from the keyboard's keys, at a frame's start, before any widget takes them: Tab and
/// the arrows move it among the places that took it last frame, Enter, Space or the pick up keys
/// drop it, and Escape, a press of the button, or a modal dialog opened puts it back.
fn keyboard_keys(ctx: &mut Context, escape: Option<usize>, cut_off: bool) {
    if cut_off || ctx.input.primary.pressed {
        *drag(ctx) = DragState::default();
        return;
    }
    if let Some(i) = escape {
        *drag(ctx) = DragState::default();
        ctx.input.events.remove(i); // input gate: exempt
        return;
    }
    let m = ctx.input.modifiers;
    let mut events = std::mem::take(&mut ctx.input.events); // input gate: exempt
    let st = drag(ctx);
    let n = st.places_before;
    events.retain(|e| {
        let step: isize = match e {
            InputEvent::Key(Key::Tab) if m.shift => -1,
            InputEvent::Key(Key::Tab | Key::Down | Key::Right) => 1,
            InputEvent::Key(Key::Up | Key::Left) => -1,
            InputEvent::Key(Key::Enter | Key::Space) => {
                st.drop_now = true;
                return false;
            }
            // (The space Space types)
            InputEvent::Text(t) if t == " " => return false,
            _ => return true,
        };
        if n > 0 {
            st.at = (st.at as isize + step).rem_euclid(n as isize) as usize;
        }
        false
    });
    ctx.input.events = events; // input gate: exempt
}

/// At a frame's end: the dragged thing drawn at the pointer, above everything (a popup of its
/// own, which the pointer passes through), and a drag let go of over no target dropped.
pub(crate) fn end_frame(ctx: &mut Context) {
    let Some(st) = ctx.memory.data.get(&DND).and_then(|d| d.downcast_ref::<DragState>()) else { return };
    if st.source.is_none() {
        if st.cancelled && !ctx.input.primary.down {
            *drag(ctx) = DragState::default();
        }
        return;
    }
    let (label, drawn, keyboard) = (st.label.clone(), st.ghost_drawn, st.keyboard);
    if keyboard {
        let st = drag(ctx);
        // Dropped where nothing took it: put back
        if st.drop_now {
            *st = DragState::default();
            return;
        }
        // For a screen reader: what's picked up, and where it is
        let (at, n) = (st.at, st.places.len());
        st.places_before = n;
        let place = if n == 0 { "no place takes it here".to_string() } else { format!("over place {} of {n}", at.min(n - 1) + 1) };
        let said = format!("{label} picked up, {place}. Tab or the arrow keys move it, Enter drops it, Escape puts it back");
        let p = keyboard_point(st);
        st.places.clear();
        let node = ctx.access.node(DND.with("status"), crate::access::AccessTree::ROOT, crate::access::Role::Status, Rect::from_min_size(p, vec2(1.0, 1.0)));
        node.label = said;
        if drawn {
            drag(ctx).ghost_drawn = false;
            return;
        }
        draw_label(ctx, &label, p);
        return;
    }
    if ctx.input.primary.released {
        *drag(ctx) = DragState::default();
        return;
    }
    // Past the window's edge (or at it: a window as big as the screen has nothing past it), the
    // system goes on with files
    if !drag(ctx).files.is_empty()
        && let (Some(p), Some(window)) = (ctx.input.pointer, ctx.window_rect())
        && !window.expand(-1.0).contains(p)
    {
        let st = std::mem::replace(drag(ctx), DragState { cancelled: true, ..Default::default() });
        ctx.output.files_dragged_out = st.files;
        ctx.output.needs_repaint = true;
        return;
    }
    ctx.output.cursor = CursorIcon::Grabbing;
    ctx.output.needs_repaint = true;
    ctx.output.wants_pointer = true;
    if drawn {
        drag(ctx).ghost_drawn = false;
        return;
    }
    let Some(p) = ctx.input.pointer else { return };
    draw_label(ctx, &label, p);
}

/// The dragged widget's label drawn by point `p`, above everything: kept in the window, a label wider than it wrapping
/// (it ran on past the window's edge).
fn draw_label(ctx: &mut Context, label: &str, p: crate::geom::Vec2) {
    let theme = ctx.theme.clone();
    let pad = theme.button_padding;
    let window = ctx.window_rect().unwrap_or(Rect::EVERYTHING);
    let most = window.width() - pad.x * 2.0;
    let wrap = (most.is_finite() && most > 0.0).then_some(most);
    let g = ctx.fonts.layout(if label.is_empty() { " " } else { label }, crate::text::FontId::DEFAULT, theme.text_size, wrap);
    let size = g.size + pad * 2.0;
    let r = Rect::from_min_size(ghost_at(p, size, window), size);
    let area = ctx.painter.begin_area(DND.with("ghost"), true);
    ctx.painter.rect(LayerId::Tooltip, Rect::EVERYTHING, r, theme.popup_bg.alpha(0.92), theme.radius);
    ctx.painter.rect_stroke(LayerId::Tooltip, Rect::EVERYTHING, r, theme.accent, theme.radius, 1.0);
    ctx.painter.text(LayerId::Tooltip, Rect::EVERYTHING, r.min + pad, &g, theme.text);
    ctx.painter.end_area(area, r);
}

impl Ui<'_> {
    /// Makes the widget of `response` draggable, carrying `payload`: once the pointer held on it
    /// moves a few points, it's dragged (its label drawn following the pointer) until let go of
    /// over a `drop_target` taking a `T`, which gets the payload, or anywhere else, or Escape is
    /// pressed. The widget needs a sense that's pressed (a button, a selectable, a label made
    /// with `interact`). Returns whether it's being dragged.
    pub fn drag_source<T: Any + Send>(&mut self, response: &Response, payload: T) -> bool {
        let id = response.id;
        let st = drag(self.ctx);
        if st.source.is_some() || st.cancelled {
            return st.source == Some(id);
        }
        // Picked up from the keyboard: Ctrl+Shift+Space on it while focused (or the item the
        // keyboard is on in a focused tree)
        let keyed = response.has_focus || super::tree::keyboard_on_item(self.ctx, id);
        if keyed && response.enabled && self.shortcut(crate::input::Modifiers::COMMAND_SHIFT, Key::Space) {
            let label = self.ctx.access.get(id).map(|n| n.label.clone()).unwrap_or_default();
            // (And the space it typed)
            let _ = self.take_event(|e| matches!(e, InputEvent::Text(t) if t == " "));
            *drag(self.ctx) = DragState { source: Some(id), payload: Some(Box::new(payload)), label, keyboard: true, from: response.rect, ..Default::default() };
            // (A frame at once, to find every place that takes it)
            self.ctx.output.needs_repaint = true;
            return true;
        }
        let held = response.is_pointer_down && self.ctx.memory.active == Some(id) && !self.ctx.memory.active_secondary;
        let moved = self.ctx.input.pointer.is_some_and(|p| (p - self.ctx.memory.drag_origin).length() > DRAG_THRESHOLD);
        if !(held && moved && response.enabled) {
            return false;
        }
        let label = self.ctx.access.get(id).map(|n| n.label.clone()).unwrap_or_default();
        // (Let go of over itself, this press is a drag, not a click)
        self.ctx.memory.active_dragged = true;
        *drag(self.ctx) = DragState { source: Some(id), payload: Some(Box::new(payload)), label, ..Default::default() };
        true
    }

    /// Lets the drag in progress go on out of the window, as `files` (full paths) for other apps
    /// to take: once the pointer is past the window's edge, the drag here ends, and the system's
    /// takes over (`FrameOutput::files_dragged_out`). Called each frame of the drag, or once;
    /// does nothing when nothing is dragged, or from the keyboard.
    pub fn drag_files_out(&mut self, files: Vec<std::path::PathBuf>) {
        let st = drag(self.ctx);
        if st.source.is_some() && !st.keyboard {
            st.files = files;
        }
    }

    /// Draws what follows the pointer during the drag in progress with `add` (laid out in a
    /// row, framed as the dragged label is, above everything and passing the pointer through),
    /// in place of the dragged widget's label: its icon and name, say. Called each frame of
    /// the drag; does nothing when nothing is dragged.
    pub fn drag_ghost(&mut self, add: impl FnOnce(&mut Ui)) {
        let st = drag(self.ctx);
        if st.source.is_none() {
            return;
        }
        let at = if st.keyboard { Some(keyboard_point(st)) } else { self.ctx.input.pointer };
        let Some(p) = at else { return };
        let st = drag(self.ctx);
        let last = st.ghost_size;
        st.ghost_drawn = true;
        let theme = self.theme().clone();
        let pad = theme.button_padding;
        // Placed where it fits in the window as last drawn, in the room from there to the window's edge (what's in it
        // ran on past the window's edge); what in it is narrowed to that room is counted in its size for next frame
        let window = self.ctx.window_rect().unwrap_or(Rect::EVERYTHING);
        let at = ghost_at(p, last, window) + pad;
        let room = Rect::from_min_max(at, vec2((window.max.x - pad.x).min(at.x + 4096.0).max(at.x + 1.0), at.y + 4096.0));
        let outer = super::containers::narrowed_begin(self.ctx);
        let size = self.popup_area_at(DND.with("ghost"), room, false, true, |ui| {
            let bg = ui.ctx.painter.placeholder(LayerId::Popup, Rect::EVERYTHING);
            ui.horizontal(add);
            let used = ui.used_rect();
            let frame = Rect::from_min_max(used.min - pad, used.max + pad);
            ui.ctx.painter.fill_placeholder(LayerId::Popup, bg, frame, theme.popup_bg.alpha(0.92), theme.radius);
            ui.ctx.painter.rect_stroke(LayerId::Popup, Rect::EVERYTHING, frame, theme.accent, theme.radius, 1.0);
            (frame.size(), frame)
        });
        let narrowed = super::containers::narrowed_end(self.ctx, outer);
        let size = vec2(size.x + narrowed, size.y);
        if (size - last).length() > 0.5 {
            drag(self.ctx).ghost_size = size;
            self.ctx.output.needs_repaint = true;
        }
    }

    /// `drop_target` without its highlight: for a target that shows where a drop would go
    /// itself (a line between rows).
    pub fn drop_target_unmarked<T: Any + Send>(&mut self, rect: Rect) -> Option<T> {
        let dropping = self.ctx.input.primary.released || drag(self.ctx).drop_now;
        if !self.drag_hovering::<T>(rect) || !dropping {
            return None;
        }
        let st = drag(self.ctx);
        let payload = st.payload.take()?;
        *st = DragState::default();
        payload.downcast::<T>().ok().map(|b| *b)
    }

    /// A place things carrying a `T` can be dropped: while one is dragged over `rect` it's
    /// highlighted, and when let go of there, its payload is returned (once). Things carrying
    /// another type pass it by, and a disabled one takes nothing.
    pub fn drop_target<T: Any + Send>(&mut self, rect: Rect) -> Option<T> {
        if !self.drag_hovering::<T>(rect) {
            return None;
        }
        let theme = self.theme().clone();
        self.paint_rect(rect, theme.accent.alpha(0.18), theme.radius);
        self.paint_stroke(rect, theme.accent, theme.radius, 2.0);
        self.drop_target_unmarked(rect)
    }

    /// Whether a thing carrying a `T` is being dragged over `rect` (a list working out where
    /// in it a drop would go, say). Never in a disabled UI, or behind an open modal dialog:
    /// nothing can be dropped there.
    ///
    /// Dragged from the keyboard, it's over the place the keys moved it to: each `rect` asked
    /// about is a place, in the order asked (the same rect asked again is the same place).
    pub fn drag_hovering<T: Any + Send>(&mut self, rect: Rect) -> bool {
        if !self.enabled || self.drag_payload::<T>().is_none() {
            return false;
        }
        if drag(self.ctx).keyboard {
            if self.behind_modal() {
                return false;
            }
            let st = drag(self.ctx);
            let k = match st.places.iter().position(|r| *r == rect) {
                Some(k) => k,
                None => {
                    st.places.push(rect);
                    st.places.len() - 1
                }
            };
            return k == st.at.min(st.places_before.max(1) - 1);
        }
        // (`pointer_over` is never true behind one)
        self.pointer_over(rect)
    }

    /// What the thing being dragged carries, when it's a `T`.
    pub fn drag_payload<T: Any + Send>(&self) -> Option<&T> {
        let st = self.ctx.memory.data.get(&DND)?.downcast_ref::<DragState>()?;
        st.payload.as_ref()?.downcast_ref::<T>()
    }

    /// The widget being dragged, if any.
    pub fn dragged(&self) -> Option<Id> {
        self.ctx.memory.data.get(&DND)?.downcast_ref::<DragState>()?.source
    }

    /// Ends the drag in progress, dropping nothing.
    pub fn cancel_drag(&mut self) {
        let st = drag(self.ctx);
        if st.source.is_some() {
            *st = DragState { cancelled: true, ..Default::default() };
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::access::Role;
    use crate::geom::vec2;
    use crate::harness::Harness;
    use crate::input::Key;
    use crate::ui::Ui;

    /// Two lists of names and a folder: names are dragged between the lists, and into the
    /// folder; numbers can't be dropped on the lists.
    #[derive(Default)]
    struct Lists {
        left: Vec<String>,
        right: Vec<String>,
        folder: Vec<String>,
        dragging: Option<String>,
        /// Items whose button was clicked.
        clicked: Vec<String>,
    }

    fn app(ui: &mut Ui, s: &mut Lists) {
        s.dragging = None;
        ui.columns(3, |col, ui| {
            let (items, name) = match col {
                0 => (&mut s.left, "Left"),
                1 => (&mut s.right, "Right"),
                _ => (&mut s.folder, "Folder"),
            };
            let bg = ui.theme().group_bg;
            let (_, rect) = ui.frame(bg, 6.0, |ui| {
                ui.label(name);
                for (i, item) in items.iter().enumerate() {
                    let r = ui.push_id(i, |ui| ui.button(item));
                    if r.clicked() {
                        s.clicked.push(item.clone());
                    }
                    if ui.drag_source(&r, (col, i)) {
                        s.dragging = Some(item.clone());
                    }
                }
                // (A target for numbers too: nothing of that kind is ever dragged)
                ui.allocate(vec2(10.0, 80.0));
            });
            let _ = ui.drop_target::<u32>(rect);
            if let Some((from, i)) = ui.drop_target::<(usize, usize)>(rect)
                && from != col
            {
                let item = match from {
                    0 => s.left.remove(i),
                    1 => s.right.remove(i),
                    _ => s.folder.remove(i),
                };
                match col {
                    0 => s.left.push(item),
                    1 => s.right.push(item),
                    _ => s.folder.push(item),
                }
            }
        });
    }

    fn lists() -> Lists {
        Lists { left: vec!["Apples".into(), "Pears".into()], right: vec!["Plums".into()], ..Default::default() }
    }

    #[test]
    fn an_item_is_dragged_from_one_list_to_another_and_into_a_folder() {
        let mut h = Harness::new_state(app, lists());
        let from = h.get(Role::Button, "Pears").rect.center();
        let to = h.get(Role::Label, "Right").rect.center() + vec2(0.0, 40.0);
        h.drag_at(from, to, 6);
        assert_eq!(h.state().left, vec!["Apples"]);
        assert_eq!(h.state().right, vec!["Plums", "Pears"]);
        let from = h.get(Role::Button, "Plums").rect.center();
        let to = h.get(Role::Label, "Folder").rect.center() + vec2(0.0, 40.0);
        h.drag_at(from, to, 6);
        assert_eq!(h.state().folder, vec!["Plums"]);
        assert_eq!(h.state().right, vec!["Pears"]);
    }

    fn said(h: &Harness<'_, Lists>) -> String {
        h.all(Role::Status).into_iter().map(|n| n.label).collect::<Vec<_>>().join("|")
    }

    #[test]
    fn an_item_is_picked_up_moved_and_dropped_from_the_keyboard() {
        use crate::input::Modifiers;
        let mut h = Harness::new_state(app, lists());
        h.focus(Role::Button, "Pears");
        h.shortcut(Modifiers::COMMAND_SHIFT, Key::Space);
        h.step();
        assert_eq!(h.state().dragging.as_deref(), Some("Pears"));
        assert!(said(&h).starts_with("Pears picked up, over place 1 of 3"), "{}", said(&h));
        // Tab to the next place (the right list), and Enter drops it there
        h.press(Key::Tab);
        assert!(said(&h).contains("over place 2 of 3"), "{}", said(&h));
        assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("Pears"), "Tab moved the drag, not focus");
        h.press(Key::Enter);
        assert_eq!(h.state().left, vec!["Apples"]);
        assert_eq!(h.state().right, vec!["Plums", "Pears"]);
        assert_eq!(h.state().dragging, None);
        assert!(said(&h).is_empty(), "nothing said once dropped");
        assert!(h.state().clicked.is_empty(), "Enter dropped it, and pressed nothing");
        // The arrows go round both ways; Escape puts it back
        h.focus(Role::Button, "Apples");
        h.shortcut(Modifiers::COMMAND_SHIFT, Key::Space);
        h.press(Key::Up);
        assert!(said(&h).contains("over place 3 of 3"), "{}", said(&h));
        h.press(Key::Escape);
        assert_eq!(h.state().dragging, None);
        assert_eq!(h.state().left, vec!["Apples"]);
        assert!(h.state().folder.is_empty());
    }

    #[test]
    fn the_item_the_keyboard_is_on_in_a_tree_is_picked_up() {
        use crate::input::Modifiers;
        let mut h = Harness::new_state(
            |ui, s: &mut (Vec<String>, Option<String>)| {
                ui.tree("t", "Files", |ui| {
                    for name in ["a.txt", "b.txt"] {
                        let r = ui.tree_node(name, name, false, false, false, |_| {});
                        ui.drag_source(&r, name.to_string());
                    }
                });
                let r = ui.label("Bin");
                if let Some(got) = ui.drop_target::<String>(r.rect) {
                    s.0.push(got);
                }
            },
            (Vec::new(), None),
        );
        h.click(Role::TreeItem, "a.txt");
        h.press(Key::Down);
        h.shortcut(Modifiers::COMMAND_SHIFT, Key::Space);
        h.press(Key::Enter);
        assert_eq!(h.state().0, ["b.txt"]);
    }

    #[test]
    fn a_drag_shows_what_is_dragged_and_dropping_on_nothing_changes_nothing() {
        let mut h = Harness::new_state(app, lists());
        let from = h.get(Role::Button, "Apples").rect.center();
        h.ctx().set_separate_popups(true);
        // Pressed and moved, not let go
        h.drag_hold(from, from + vec2(30.0, 0.0));
        assert_eq!(h.state().dragging.as_deref(), Some("Apples"));
        assert_eq!(h.output().popups.len(), 1, "the dragged thing is drawn above everything");
        // Let go over nothing
        h.release_at(from + vec2(5.0, 500.0));
        assert_eq!(h.state().dragging, None);
        assert!(h.output().popups.is_empty());
        assert_eq!(h.state().left, vec!["Apples", "Pears"]);
    }

    /// A file dragged past the window's edge is handed to the system once, and the drag here is
    /// over; let go of within the window, it's a drag as any other, and a thing with no files
    /// never leaves.
    #[test]
    fn files_dragged_past_the_windows_edge_go_out_of_it() {
        let mut h = Harness::new(|ui: &mut Ui| {
            let file = ui.button("a.txt");
            if ui.drag_source(&file, 1u32) {
                ui.drag_files_out(vec!["/files/a.txt".into()]);
            }
            let plain = ui.button("plain");
            ui.drag_source(&plain, 2u32);
        });
        h.set_size(vec2(400.0, 300.0));
        h.step();
        let from = h.get(Role::Button, "a.txt").rect.center();
        h.drag_hold(from, vec2(200.0, 200.0));
        assert!(h.output().files_dragged_out.is_empty(), "still inside");
        h.release_at(vec2(200.0, 200.0));
        assert!(h.output().files_dragged_out.is_empty());
        // (`drag_hold` runs frames past the first outside: gathered as they go)
        for outside in [vec2(420.0, 200.0), vec2(399.5, 200.0)] {
            let gone = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            let down = crate::input::ButtonState { down: true, pressed: false, released: false };
            for (at, pressed) in [(from, true), (vec2(200.0, 200.0), false), (outside, false), (outside, false)] {
                h.run(crate::input::UiInput { pointer: Some(at), primary: crate::input::ButtonState { pressed, ..down }, ..Default::default() });
                gone.borrow_mut().extend(h.output().files_dragged_out.clone());
            }
            assert_eq!(*gone.borrow(), vec![std::path::PathBuf::from("/files/a.txt")], "once, at {outside:?}");
            h.release_at(outside);
        }
        let plain = h.get(Role::Button, "plain").rect.center();
        h.drag_hold(plain, vec2(420.0, 200.0));
        assert!(h.output().files_dragged_out.is_empty());
        h.release_at(vec2(420.0, 200.0));
    }

    #[test]
    fn escape_cancels_a_drag_until_the_button_is_let_go() {
        let mut h = Harness::new_state(app, lists());
        let from = h.get(Role::Button, "Apples").rect.center();
        let over_right = h.get(Role::Label, "Right").rect.center() + vec2(0.0, 40.0);
        h.drag_hold(from, over_right);
        assert_eq!(h.state().dragging.as_deref(), Some("Apples"));
        h.press(Key::Escape);
        assert_eq!(h.state().dragging, None, "cancelled");
        h.release_at(over_right);
        assert_eq!(h.state().right, vec!["Plums"], "nothing dropped");
        assert_eq!(h.state().left, vec!["Apples", "Pears"]);
    }

    #[test]
    fn a_drag_let_go_of_over_its_own_widget_is_not_a_click() {
        let mut h = Harness::new_state(app, lists());
        let from = h.get(Role::Button, "Apples").rect.center();
        h.drag_hold(from, from + vec2(30.0, 0.0));
        h.release_at(from);
        assert!(h.state().clicked.is_empty(), "dragged away and back: no click");
        // Cancelled, then let go over it
        h.drag_hold(from, from + vec2(30.0, 0.0));
        h.press(Key::Escape);
        h.release_at(from);
        assert!(h.state().clicked.is_empty(), "a cancelled drag is no click either");
        h.click(Role::Button, "Apples");
        assert_eq!(h.state().clicked, vec!["Apples"], "the next press clicks");
    }

    /// What follows the pointer to the window's edge stays in the window (it ran on past it): moved left as far as it
    /// takes, so a label that fits the window shows whole, one wider than it wrapping (the dragged widget's label) or
    /// ending with "…" (one the app draws).
    #[test]
    fn what_follows_the_pointer_to_the_windows_edge_stays_in_the_window() {
        const LONG: &str = "3b8e5d21-7c4f-4a90-b6e2-9d1f0a5c8e47.md in .taskproxy/pages, and more besides";
        const MIDDLING: &str = "Moved to another list";
        for (app_drawn, label) in [(false, LONG), (true, LONG), (true, MIDDLING)] {
            let mut h = Harness::new(move |ui| {
                let r = ui.button("Item");
                // (Named for what it carries: the label drawn following the pointer)
                ui.access(&r, Role::Button, LONG);
                if ui.drag_source(&r, 1u32) && app_drawn {
                    ui.drag_ghost(|ui| {
                        ui.label(label);
                    });
                }
            });
            h.ctx().set_separate_popups(true);
            h.set_size(vec2(300.0, 300.0)).step();
            let from = h.get(Role::Button, LONG).rect.center();
            h.drag_hold(from, vec2(290.0, 280.0));
            h.steps(2);
            let window = crate::geom::Rect::from_min_size(vec2(0.0, 0.0), vec2(300.0, 300.0));
            let ghost = h.output().popups.iter().find(|p| p.id == super::DND.with("ghost")).expect("drawn").rect;
            assert!(window.contains(ghost.min) && ghost.max.x <= 300.5 && ghost.max.y <= 300.5, "{label}: {ghost:?}");
            if app_drawn {
                let shown = h.get(Role::Label, label);
                assert!(shown.rect.max.x <= 300.5, "{label}: {:?}", shown.rect);
                assert_eq!(shown.description.is_none(), label == MIDDLING, "{label}: whole when it fits the window");
            }
        }
    }

    #[test]
    fn what_follows_the_pointer_can_be_drawn_by_the_app_and_an_unmarked_target_takes_the_drop() {
        let mut h = Harness::new_state(
            |ui, got: &mut Option<u32>| {
                let r = ui.button("Seven");
                if ui.drag_source(&r, 7u32) {
                    ui.drag_ghost(|ui| {
                        ui.label("Seven, dragged");
                    });
                }
                let bg = ui.theme().group_bg;
                let (_, rect) = ui.frame(bg, 6.0, |ui| {
                    ui.label("Target");
                    ui.allocate(vec2(200.0, 80.0));
                });
                if let Some(v) = ui.drop_target_unmarked::<u32>(rect) {
                    *got = Some(v);
                }
            },
            None,
        );
        h.ctx().set_separate_popups(true);
        let from = h.get(Role::Button, "Seven").rect.center();
        h.drag_hold(from, from + vec2(30.0, 0.0));
        assert!(h.query(Role::Label, "Seven, dragged").is_some(), "the app's ghost follows the pointer");
        assert_eq!(h.output().popups.len(), 1, "in place of the label, not beside it");
        let to = h.get_label("Target").rect.center() + vec2(0.0, 30.0);
        h.release_at(to);
        assert_eq!(*h.state(), Some(7));
        assert!(h.query(Role::Label, "Seven, dragged").is_none());
        assert!(h.output().popups.is_empty());
    }

    #[test]
    fn a_disabled_drop_target_takes_nothing() {
        let mut h = Harness::new_state(
            |ui, s: &mut (Option<u32>, bool)| {
                let r = ui.button("Seven");
                ui.drag_source(&r, 7u32);
                let bg = ui.theme().group_bg;
                let (_, rect) = ui.frame(bg, 6.0, |ui| {
                    ui.label("Locked");
                    ui.allocate(vec2(200.0, 80.0));
                });
                ui.add_enabled(false, |ui| {
                    s.1 |= ui.drag_hovering::<u32>(rect);
                    if let Some(v) = ui.drop_target::<u32>(rect) {
                        s.0 = Some(v);
                    }
                });
            },
            (None, false),
        );
        let from = h.get(Role::Button, "Seven").rect.center();
        let to = h.get(Role::Label, "Locked").rect.center() + vec2(0.0, 30.0);
        h.drag_hold(from, to);
        assert!(!h.state().1, "not shown as a place to drop");
        h.release_at(to);
        assert_eq!(h.state().0, None);
    }

    #[test]
    fn a_short_press_is_a_click_not_a_drag() {
        let mut h = Harness::new_state(app, lists());
        h.click(Role::Button, "Apples");
        assert_eq!(h.state().dragging, None);
        assert_eq!(h.state().left, vec!["Apples", "Pears"]);
    }

    /// An item behind a dialog, and a drop target in the dialog; or the other way round.
    #[derive(Default)]
    struct Modal {
        open: bool,
        source_in_dialog: bool,
        got: Option<u32>,
    }

    fn modal(ui: &mut Ui, s: &mut Modal) {
        let mut got = None;
        if !s.source_in_dialog {
            let r = ui.button("Item");
            ui.drag_source(&r, 7u32);
        } else {
            let bg = ui.theme().group_bg;
            let (_, rect) = ui.frame(bg, 6.0, |ui| {
                ui.label("Behind");
                ui.allocate(vec2(200.0, 80.0));
            });
            got = ui.drop_target::<u32>(rect);
        }
        let inside = s.source_in_dialog;
        ui.dialog(&mut s.open, "Modal", |ui| {
            if inside {
                let r = ui.button("Inside");
                ui.drag_source(&r, 9u32);
            } else {
                let bg = ui.theme().group_bg;
                let (_, rect) = ui.frame(bg, 6.0, |ui| {
                    ui.label("Target");
                    ui.allocate(vec2(200.0, 80.0));
                });
                got = ui.drop_target::<u32>(rect);
            }
        });
        if got.is_some() {
            s.got = got;
        }
    }

    #[test]
    fn a_drag_within_a_dialog_drawn_in_a_modal_one_is_dropped() {
        let mut h = Harness::new_state(
            |ui: &mut Ui, got: &mut Option<u32>| {
                let mut open = (true, true);
                ui.dialog(&mut open.0, "Modal", |ui| {
                    crate::widgets::Dialog::new("Inner").modal(false).closable(false).show(ui, &mut open.1, |ui| {
                        let r = ui.button("Inside");
                        ui.drag_source(&r, 9u32);
                        let bg = ui.theme().group_bg;
                        let (_, rect) = ui.frame(bg, 6.0, |ui| {
                            ui.label("Target");
                            ui.allocate(vec2(200.0, 80.0));
                        });
                        if let Some(v) = ui.drop_target::<u32>(rect) {
                            *got = Some(v);
                        }
                    });
                });
            },
            None,
        );
        h.steps(2);
        let from = h.get(crate::access::Role::Button, "Inside").rect.center();
        let to = h.get_label("Target").rect.center() + vec2(0.0, 20.0);
        h.drag_hold(from, from + vec2(20.0, 0.0));
        h.drag_hold(from + vec2(20.0, 0.0), to);
        h.release_at(to);
        assert_eq!(*h.state(), Some(9), "not cancelled as from behind the modal dialog");
    }

    #[test]
    fn nothing_is_dragged_across_a_modal_dialog() {
        // Dragged from behind it, and the dialog opened during the drag: cancelled
        let mut h = Harness::new_state(modal, Modal::default());
        let from = h.get(crate::access::Role::Button, "Item").rect.center();
        h.drag_hold(from, from + vec2(20.0, 0.0));
        h.state_mut().open = true;
        h.steps(2);
        let to = h.get_label("Target").rect.center() + vec2(0.0, 20.0);
        h.drag_hold(from + vec2(20.0, 0.0), to);
        h.release_at(to);
        assert_eq!(h.state().got, None, "a payload from behind the modal dialog isn't dropped in it");
        // Dragged from in it: nothing behind it takes the drop
        let mut h = Harness::new_state(modal, Modal { open: true, source_in_dialog: true, got: None });
        h.steps(2);
        let from = h.get(crate::access::Role::Button, "Inside").rect.center();
        let to = h.get_label("Behind").rect.center() + vec2(0.0, 20.0);
        h.drag_hold(from, from + vec2(20.0, 0.0));
        h.drag_hold(from + vec2(20.0, 0.0), to);
        h.release_at(to);
        assert_eq!(h.state().got, None, "nor one from in it dropped behind it");
    }

}
