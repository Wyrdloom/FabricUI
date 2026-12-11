//! Messages from actions, placed by the button whose action they report, as Task Proxy's
//! `actionNote` places a `webui-alert` after the button's row: one note a row, kept until
//! another replaces it or it's cleared.

use crate::access::Role;
use crate::context::Id;
use crate::geom::{Rect, vec2};
use crate::theme::Variant;
use crate::ui::{Response, Ui};
use std::collections::{HashMap, HashSet};

/// Where the notes are kept, in the context's memory.
const NOTES: Id = Id(0x00fa_b51c_a07e_0001);

#[derive(Default)]
pub(crate) struct Notes {
    /// Each row's note (or a widget's own, outside a row).
    by_row: HashMap<Id, (String, Variant)>,
    /// The rows being drawn, innermost last.
    stack: Vec<Id>,
    /// Rows drawn this frame, and which frame that is.
    rows: HashSet<Id>,
    frame: u64,
    /// The frame each note's row (or widget) was last drawn or given it in.
    seen: HashMap<Id, u64>,
    /// The row each widget drawn in a row was in, and the frame each row was last drawn: a
    /// note reported before its row is drawn in a frame finds it here (it was kept as the
    /// widget's own, and never shown, 2026-12-03).
    row_of: HashMap<Id, Id>,
    drawn: HashMap<Id, u64>,
    /// The widgets each row held as last drawn: those it no longer holds leave `row_of` then (a row
    /// drawn every frame whose widgets' ids change kept every one it ever held).
    members: HashMap<Id, Vec<Id>>,
}

impl Notes {
    /// Drops the notes of rows not drawn for `after` frames (a row of an item since deleted).
    pub(crate) fn forget(&mut self, now: u64, after: u64) {
        let seen = &mut self.seen;
        self.by_row.retain(|row, _| seen.get(row).is_some_and(|&s| now.saturating_sub(s) < after));
        let by_row = &self.by_row;
        seen.retain(|row, _| by_row.contains_key(row));
        self.drawn.retain(|_, &mut s| now.saturating_sub(s) < after);
        let drawn = &self.drawn;
        self.row_of.retain(|_, row| drawn.contains_key(row));
        self.members.retain(|row, _| drawn.contains_key(row));
    }

    /// Row `row` drawn (or given a note) this frame.
    fn saw(&mut self, row: Id) {
        if self.by_row.contains_key(&row) {
            self.seen.insert(row, self.frame);
        }
    }
}

impl Ui<'_> {
    fn notes(&mut self) -> &mut Notes {
        let frame = self.ctx.memory.frame;
        let n = self.ctx.state::<Notes>(NOTES);
        if n.frame != frame {
            n.frame = frame;
            n.rows.clear();
        }
        n
    }

    /// A row of buttons (wrapping) whose actions report what they did in a note under it
    /// (`action_note`), across the row's width. Returns what `f` returned.
    pub fn action_row<R>(&mut self, f: impl FnOnce(&mut Ui) -> R) -> R {
        let row = self.next_id();
        let start = self.cursor();
        self.access_node(row, Rect::from_min_size(start, vec2(0.0, 0.0)), Role::Group, "");
        let n = self.notes();
        n.rows.insert(row);
        n.stack.push(row);
        let r = self.with_access_parent(row, |ui| ui.horizontal_wrapped(f));
        self.notes().stack.pop();
        // What was drawn in it, for notes reported before it's drawn in a later frame
        let mut inside = Vec::new();
        let mut walk = vec![row];
        while let Some(a) = walk.pop() {
            if let Some(node) = self.ctx.access.get(a) {
                inside.extend(node.children.iter().copied());
                walk.extend(node.children.iter().copied());
            }
        }
        let frame = self.ctx.memory.frame;
        let n = self.notes();
        n.drawn.insert(row, frame);
        if n.members.get(&row) != Some(&inside) {
            for w in n.members.insert(row, inside.clone()).unwrap_or_default() {
                if n.row_of.get(&w) == Some(&row) {
                    n.row_of.remove(&w);
                }
            }
            n.row_of.extend(inside.into_iter().map(|w| (w, row)));
        }
        n.saw(row);
        let note = self.notes().by_row.get(&row).cloned();
        if let Some((text, variant)) = note {
            self.with_access_parent(row, |ui| ui.note_box(row.with("note"), &text, variant));
        }
        let end = self.used_rect();
        self.set_access_rect(row, Rect::from_min_max(start, vec2(end.max.x.max(start.x), self.cursor().y)));
        r
    }

    /// Reports what `response`'s button did: `text` in a note of `variant` after the button's
    /// row (`action_row`), replacing the row's last note, until replaced or cleared. A button
    /// not in a row keeps it as its own, drawn where `show_action_note` is called.
    pub fn action_note(&mut self, response: &Response, text: &str, variant: Variant) {
        let row = self.note_row(response.id);
        let n = self.notes();
        n.by_row.insert(row, (text.to_string(), variant));
        n.saw(row);
    }

    /// Takes away the note of `response`'s row.
    pub fn clear_action_note(&mut self, response: &Response) {
        let row = self.note_row(response.id);
        self.notes().by_row.remove(&row);
    }

    /// Draws the note of `response`'s own (a button not in an `action_row`) here, if it has one.
    pub fn show_action_note(&mut self, response: &Response) {
        self.notes().saw(response.id);
        let note = self.notes().by_row.get(&response.id).cloned();
        if let Some((text, variant)) = note {
            self.note_box(response.id.with("note"), &text, variant);
        }
    }

    /// The row a widget is in: the nearest row above it in the accessibility tree, the row
    /// it was last drawn in (its row not drawn yet this frame), the row being drawn, or the
    /// widget itself.
    fn note_row(&mut self, id: Id) -> Id {
        let rows = self.notes().rows.clone();
        let mut at = Some(id);
        while let Some(a) = at {
            if rows.contains(&a) {
                return a;
            }
            at = self.ctx.access.get(a).and_then(|n| n.parent);
        }
        let n = self.notes();
        n.row_of.get(&id).or(n.stack.last()).copied().unwrap_or(id)
    }

    /// A note as Web UI's alerts look: its variant's colours, a stripe down its side, and its
    /// text wrapped to the width. A screen reader reads it out (an alert).
    fn note_box(&mut self, id: Id, text: &str, variant: Variant) {
        let theme = self.theme().clone();
        let v = theme.variant(variant);
        let pad = theme.button_padding;
        let w = self.available_width();
        let g = self.layout_text(text, theme.text_size, Some((w - pad.x * 2.0 - 4.0).max(20.0)));
        let rect = self.allocate(vec2(w, g.size.y + pad.y * 2.0 + 4.0));
        self.paint_rect(rect, v.bg, theme.radius);
        self.paint_rect(Rect::from_min_size(rect.min, vec2(4.0, rect.height())), v.border, theme.radius);
        self.paint_galley(vec2(rect.min.x + pad.x + 4.0, rect.min.y + pad.y + 2.0), &g, v.text);
        self.access_node(id, rect, Role::Alert, text);
    }
}

#[cfg(test)]
mod tests {
    use crate::access::Role;
    use crate::harness::Harness;
    use crate::theme::Variant;
    use crate::ui::Ui;

    fn app(ui: &mut Ui) {
        ui.action_row(|ui| {
            let save = ui.button("Save");
            if save.clicked() {
                ui.action_note(&save, "Saved.", Variant::Success);
            }
            let check = ui.button("Check");
            if check.clicked() {
                ui.action_note(&check, "Two problems found.", Variant::Warning);
            }
        });
        let other = ui.action_row(|ui| ui.button("Pull"));
        if other.clicked() {
            // (Reported after the row is drawn: it shows from the next frame)
            ui.action_note(&other, "Couldn't reach the server.", Variant::Error);
        }
        let clear = ui.button("Clear");
        if clear.clicked() {
            ui.clear_action_note(&other);
        }
        let alone = ui.button("Alone");
        if alone.clicked() {
            ui.action_note(&alone, "Done alone.", Variant::Info);
        }
        ui.show_action_note(&alone);
    }

    #[test]
    fn a_note_shows_under_the_row_of_the_button_it_reports_and_is_replaced_or_cleared() {
        let mut h = Harness::new(app);
        assert!(h.all(Role::Alert).is_empty());
        h.click(Role::Button, "Save");
        let note = h.get(Role::Alert, "Saved.");
        let save = h.get(Role::Button, "Save");
        assert_eq!(note.parent, save.parent, "in the button's row");
        let row = h.tree().get(save.parent.unwrap()).unwrap().children.clone();
        assert_eq!(row.last(), Some(&note.id), "after its buttons");
        h.click(Role::Button, "Check");
        assert!(h.query(Role::Alert, "Saved.").is_none(), "one note a row");
        h.get(Role::Alert, "Two problems found.");
        h.click(Role::Button, "Pull");
        h.get(Role::Alert, "Couldn't reach the server.");
        h.get(Role::Alert, "Two problems found.");
        h.click(Role::Button, "Clear");
        assert!(h.query(Role::Alert, "Couldn't reach the server.").is_none());
        h.click(Role::Button, "Alone");
        h.get(Role::Alert, "Done alone.");
        assert_eq!(h.all(Role::Alert).len(), 2);
    }

    /// A note reported before its button's row is drawn in the frame (a result that came in,
    /// reported at the frame's start for a button drawn the frame before) shows under that
    /// row: it was kept as the button's own, which nothing drew (2026-12-03).
    #[test]
    fn a_note_reported_before_its_row_is_drawn_shows_under_it() {
        let mut h = Harness::new_state(
            |ui, s: &mut (Option<crate::ui::Response>, bool)| {
                if let Some(r) = s.0.filter(|_| s.1) {
                    ui.action_note(&r, "Came back.", Variant::Success);
                    s.1 = false;
                }
                ui.label("Above");
                ui.action_row(|ui| {
                    let r = ui.button("Fetch");
                    if r.clicked() {
                        // (The result comes back later: reported next frame, before the row)
                        s.1 = true;
                    }
                    s.0 = Some(r);
                });
            },
            (None, false),
        );
        h.click(Role::Button, "Fetch");
        h.steps(2);
        let note = h.get(Role::Alert, "Came back.");
        assert_eq!(note.parent, h.get(Role::Button, "Fetch").parent, "in the button's row");
    }

    /// A row drawn every frame whose widgets' ids change (a button for each of a list's items, the items
    /// changing) remembers only the widgets it holds now, not every one it ever held; a note reported for one
    /// of them before the row is drawn still shows under it.
    #[test]
    fn a_row_whose_widgets_change_keeps_only_those_it_holds() {
        let mut h = Harness::new_state(
            |ui, s: &mut (u64, Option<crate::ui::Response>, bool)| {
                if let Some(r) = s.1.filter(|_| s.2) {
                    ui.action_note(&r, "Done.", Variant::Success);
                }
                ui.action_row(|ui| {
                    ui.push_id(s.0, |ui| s.1 = Some(ui.button("Run")));
                });
            },
            (0u64, None, false),
        );
        for item in 0..60 {
            h.state_mut().0 = item;
            h.step();
        }
        let widgets = h.ctx().memory.data.get(&super::NOTES).and_then(|d| d.downcast_ref::<super::Notes>()).map_or(0, |n| n.row_of.len());
        assert!(widgets <= 2, "{widgets} widgets remembered for a row of one button");
        h.state_mut().2 = true;
        h.steps(2);
        assert_eq!(h.get(Role::Alert, "Done.").parent, h.get(Role::Button, "Run").parent, "in the button's row");
    }

    #[test]
    fn notes_of_rows_no_longer_drawn_are_dropped() {
        let mut h = Harness::new_state(
            |ui, items: &mut Vec<u32>| {
                for item in items.iter() {
                    ui.push_id(item, |ui| {
                        ui.action_row(|ui| {
                            let r = ui.button(&format!("Run {item}"));
                            if r.clicked() {
                                ui.action_note(&r, "Ran.", Variant::Success);
                            }
                        });
                    });
                }
            },
            vec![1, 2],
        );
        h.ctx().memory.forget_after = 8;
        h.click(Role::Button, "Run 1").click(Role::Button, "Run 2");
        let notes = |h: &mut Harness<Vec<u32>>| h.ctx().memory.data.get(&super::NOTES).and_then(|d| d.downcast_ref::<super::Notes>()).map_or(0, |n| n.by_row.len());
        assert_eq!(notes(&mut h), 2);
        // Item 1 deleted: its row's note goes once it's not drawn for a while; item 2's stays
        h.state_mut().remove(0);
        h.steps(40);
        assert_eq!(notes(&mut h), 1);
        h.get(Role::Alert, "Ran.");
    }
}

