//! Drag and drop within a window: a widget is dragged carrying a payload of any type, drawn
//! following the pointer, and dropped on a target that takes that type (items between lists,
//! a file onto a folder). Escape cancels a drag.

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
    let (label, drawn) = (st.label.clone(), st.ghost_drawn);
    if ctx.input.primary.released {
        *drag(ctx) = DragState::default();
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
    let theme = ctx.theme.clone();
    let g = ctx.fonts.layout(if label.is_empty() { " " } else { &label }, crate::text::FontId::DEFAULT, theme.text_size, None);
    let pad = theme.button_padding;
    let r = Rect::from_min_size(p + vec2(12.0, 8.0), g.size + pad * 2.0);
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

    /// Draws what follows the pointer during the drag in progress with `add` (laid out in a
    /// row, framed as the dragged label is, above everything and passing the pointer through),
    /// in place of the dragged widget's label: its icon and name, say. Called each frame of
    /// the drag; does nothing when nothing is dragged.
    pub fn drag_ghost(&mut self, add: impl FnOnce(&mut Ui)) {
        let Some(p) = self.ctx.input.pointer else { return };
        if drag(self.ctx).source.is_none() {
            return;
        }
        drag(self.ctx).ghost_drawn = true;
        let theme = self.theme().clone();
        let pad = theme.button_padding;
        let room = Rect::from_min_size(p + vec2(12.0, 8.0) + pad, vec2(4096.0, 4096.0));
        self.popup_area_at(DND.with("ghost"), room, false, true, |ui| {
            let bg = ui.ctx.painter.placeholder(LayerId::Popup, Rect::EVERYTHING);
            ui.horizontal(add);
            let used = ui.used_rect();
            let frame = Rect::from_min_max(used.min - pad, used.max + pad);
            ui.ctx.painter.fill_placeholder(LayerId::Popup, bg, frame, theme.popup_bg.alpha(0.92), theme.radius);
            ui.ctx.painter.rect_stroke(LayerId::Popup, Rect::EVERYTHING, frame, theme.accent, theme.radius, 1.0);
            ((), frame)
        });
    }

    /// `drop_target` without its highlight: for a target that shows where a drop would go
    /// itself (a line between rows).
    pub fn drop_target_unmarked<T: Any + Send>(&mut self, rect: Rect) -> Option<T> {
        if !self.drag_hovering::<T>(rect) || !self.ctx.input.primary.released {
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
    pub fn drag_hovering<T: Any + Send>(&self, rect: Rect) -> bool {
        // (`pointer_over` is never true behind one)
        self.enabled && self.drag_payload::<T>().is_some() && self.pointer_over(rect)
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
