//! Leaving out what's far from view in a long scroll area whose parts aren't rows of a virtual list (a chat's
//! messages, a tree drawn folder by folder): each part is drawn only near what's in sight, and otherwise takes the
//! room it had.

use crate::context::Id;
use crate::geom::{Rect, vec2};
use crate::ui::{Direction, Ui};
use std::hash::Hash;

/// The size a part had when it was last drawn.
#[derive(Default)]
struct PartSize {
    width: f32,
    height: Option<f32>,
}

/// The part holding the focused widget, and the one holding the widget pressed, as last drawn.
#[derive(Default)]
struct Held {
    focus: Option<Id>,
    press: Option<Id>,
}

const HELD: &str = "near_view_held";

impl Ui<'_> {
    /// Draws a part of a long scroll area with `f` when it's in view or within a view's height of it, and otherwise
    /// only takes its room (None): what's out of sight costs next to nothing, however long the content.
    ///
    /// `height` is the part's height with the space after it, when every part's is the same (a tree's rows, as the
    /// first one drawn measured): none out of view is drawn even once. Without it, a part is drawn until it's been
    /// measured at the width it has now.
    ///
    /// It's drawn wherever it is when `always` is set (the part to scroll to, or one being dragged), while it holds
    /// the focus or the press, and while text is selected, so what's selected is copied whole. Its widgets have ids
    /// under `source`, the same however many parts before it are left out.
    pub fn near_view<R>(&mut self, source: impl Hash, height: Option<f32>, always: bool, f: impl FnOnce(&mut Ui) -> R) -> Option<R> {
        let id = self.make_id(("near_view", &source));
        let start = self.cursor();
        let width = self.available_width();
        let clip = self.clip_rect();
        let known = height.or_else(|| Some(self.ctx.state::<PartSize>(id)).filter(|s| (s.width - width).abs() < 0.5).and_then(|s| s.height));
        let held = self.ctx.state::<Held>(Id::new(HELD));
        let needed = always || held.focus == Some(id) || held.press == Some(id) || self.ctx.text_select.in_use() || self.direction() != Direction::Vertical || !clip.is_positive();
        if let Some(h) = known.filter(|_| !needed) {
            let margin = clip.height();
            if start.y + h < clip.min.y - margin || start.y > clip.max.y + margin {
                let gap = self.theme().item_spacing.y;
                self.layout.cursor.y += h;
                // (The space after it isn't part of what holds it, as after a widget drawn)
                let end = vec2(start.x, (start.y + h - gap).max(start.y));
                self.layout.used = self.layout.used.union(&Rect::from_min_max(start, end));
                return None;
            }
        }
        // (Whether the focused widget and the one pressed are drawn in it)
        let focus_before = self.ctx.memory.focus_drawn.take();
        let press_before = self.ctx.memory.active_seen;
        let r = self.push_id(source, f);
        let has_focus = self.ctx.memory.focus_drawn.is_some();
        let has_press = !press_before && self.ctx.memory.active_seen;
        if !has_focus {
            self.ctx.memory.focus_drawn = focus_before;
        }
        let held = self.ctx.state::<Held>(Id::new(HELD));
        for (holds, part) in [(has_focus, &mut held.focus), (has_press, &mut held.press)] {
            if holds {
                *part = Some(id);
            } else if *part == Some(id) {
                *part = None;
            }
        }
        if height.is_none() {
            let h = self.cursor().y - start.y;
            *self.ctx.state::<PartSize>(id) = PartSize { width, height: Some(h) };
        }
        Some(r)
    }
}

#[cfg(test)]
mod tests {
    use crate::{Harness, Key, Modifiers, Role, vec2};

    #[derive(Default)]
    struct Parts {
        drawn: Vec<usize>,
        always: Option<usize>,
        height: Option<f32>,
        clicked: Option<usize>,
    }

    fn parts(ui: &mut crate::Ui, s: &mut Parts) {
        s.drawn.clear();
        let (always, height) = (s.always, s.height);
        ui.scroll_area("parts", 200.0, |ui| {
            for n in 0..500 {
                let r = ui.near_view(("part", n), height, always == Some(n), |ui| {
                    ui.label(&format!("Part {n}"));
                    ui.button(&format!("Press {n}")).clicked()
                });
                if let Some(clicked) = r {
                    s.drawn.push(n);
                    if clicked {
                        s.clicked = Some(n);
                    }
                }
            }
            ui.label("The end");
        });
    }

    #[test]
    fn only_the_parts_near_the_view_are_drawn_and_the_rest_keep_their_room() {
        let mut h = Harness::new_state(parts, Parts::default());
        h.steps(2);
        let drawn = h.state().drawn.clone();
        assert!(drawn.len() < 60 && drawn[0] == 0, "{drawn:?}");
        let end = h.get_label("The end").rect.min.y;
        let one = h.get_label("Part 1").rect.min.y - h.get_label("Part 0").rect.min.y;
        assert!((end - h.get_label("Part 0").rect.min.y - one * 500.0).abs() < 1.0, "the end is where it was with each part drawn");
        // Scrolled down, those there are drawn, and work
        h.scroll_at(vec2(20.0, 100.0), vec2(0.0, -one * 250.0));
        h.steps(3);
        let drawn = h.state().drawn.clone();
        assert!(drawn.len() < 60 && drawn[0] > 0, "{drawn:?}");
        let middle = drawn[drawn.len() / 2];
        h.click(Role::Button, &format!("Press {middle}"));
        assert_eq!(h.state().clicked, Some(middle));
    }

    #[test]
    fn a_part_of_known_height_out_of_view_is_never_drawn() {
        let mut first = Harness::new_state(parts, Parts::default());
        first.step();
        let one = first.get_label("Part 1").rect.min.y - first.get_label("Part 0").rect.min.y;
        let h = Harness::new_state(parts, Parts { height: Some(one), always: Some(400), ..Default::default() });
        assert!(h.state().drawn.len() < 60, "{:?}", h.state().drawn);
        assert_eq!(h.state().drawn.last(), Some(&400), "but one asked for is");
    }

    #[test]
    fn the_part_with_focus_and_selected_text_stay_drawn_out_of_view() {
        let mut h = Harness::new_state(parts, Parts::default());
        h.steps(2);
        h.focus(Role::Button, "Press 1");
        h.scroll_at(vec2(20.0, 100.0), vec2(0.0, -6000.0));
        h.steps(4);
        assert_eq!(h.state().drawn[0], 1, "the focused part, then those in view: {:?}", h.state().drawn);
        assert!(h.state().drawn[1] > 10);
        // Text selected from one part to another, scrolled away from, is copied whole
        let mut h = Harness::new_state(parts, Parts::default());
        h.steps(2);
        let (a, b) = (h.get_label("Part 0").rect, h.get_label("Part 2").rect);
        h.drag_at(vec2(a.min.x + 1.0, a.center().y), vec2(b.max.x - 1.0, b.center().y), 4);
        h.scroll_at(vec2(20.0, 100.0), vec2(0.0, -6000.0));
        h.steps(4);
        h.shortcut(Modifiers::COMMAND, Key::C);
        assert_eq!(h.take_copied().as_deref(), Some("Part 0\nPart 1\nPart 2"));
    }
}
