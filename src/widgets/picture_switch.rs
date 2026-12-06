//! Web UI's `webui-switch` with icon options: one of a few options as a row of joined buttons, each showing only its
//! picture (named for screen readers and in its tooltip), the chosen one filled in the switched-on colour, wrapping
//! onto more rows where the row is narrow.

use crate::access::Role;
use crate::context::CursorIcon;
use crate::geom::{Color, Rect, Vec2, vec2};
use crate::input::{InputEvent, Key};
use crate::ui::{Response, Sense, Ui};

impl Ui<'_> {
    /// One of `names` as joined buttons `size` big, each drawn by `paint(ui, index, rect, ink)` (`rect` the button
    /// less Web UI's padding, `ink` the colour its text would be), the chosen one filled with the theme's switched-on
    /// colour and the group outlined in it, as Web UI's `webui-switch` draws icon options. `label` names the group for
    /// screen readers; each button is named by its name and shows it as its tooltip. Clicking one chooses it, and on
    /// a focused option the arrows choose the one before or after (looping), Home the first and End the last.
    /// `changed()` when the choice changed.
    pub fn segmented_pictures(&mut self, label: &str, selected: &mut usize, names: &[&str], size: Vec2, mut paint: impl FnMut(&mut Ui, usize, Rect, Color)) -> Response {
        let group = self.next_id();
        let start = Rect::from_min_size(self.cursor(), vec2(0.0, 0.0));
        self.access_node(group, start, Role::RadioGroup, label);
        let on = self.theme().button_on;
        let line = on.idle.bg;
        let text = self.theme().text;
        let saved = self.ctx.theme.item_spacing;
        self.ctx.theme.item_spacing = vec2(0.0, 0.0);
        let count = names.len();
        let mut out: Option<Response> = None;
        let mut ids = Vec::with_capacity(count);
        let mut choose: Option<usize> = None;
        let mut rects: Vec<Rect> = Vec::with_capacity(count);
        self.with_access_parent(group, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (i, name) in names.iter().enumerate() {
                    let rect = ui.allocate(size);
                    let id = ui.make_id(("picture-switch", group, i));
                    let r = ui.interact(rect, id, Sense::CLICK);
                    let chosen = *selected == i;
                    let bg = if chosen {
                        line
                    } else if r.is_pointer_down {
                        line.alpha(0.35)
                    } else if r.hovered {
                        line.alpha(0.25)
                    } else {
                        Color::TRANSPARENT
                    };
                    ui.paint_rect(rect, bg, 0.0);
                    let ink = if chosen { on.idle.text } else { text };
                    let pad = vec2((size.x * 0.3 / 2.2).round(), (size.y * 0.2 / 2.0).round());
                    paint(ui, i, Rect::from_min_max(rect.min + pad, rect.max - pad), ink);
                    if r.hovered && r.enabled {
                        ui.set_cursor_icon(CursorIcon::PointingHand);
                    }
                    if r.has_focus {
                        ui.paint_stroke(rect.expand(-3.0), ink, 2.0, 2.0);
                        while let Some(InputEvent::Key(k)) = ui.take_event(|e| matches!(e, InputEvent::Key(Key::Left | Key::Right | Key::Up | Key::Down | Key::Home | Key::End))) {
                            let at = choose.unwrap_or(i);
                            choose = Some(match k {
                                Key::Right | Key::Down => (at + 1) % count,
                                Key::Left | Key::Up => (at + count - 1) % count,
                                Key::Home => 0,
                                _ => count - 1,
                            });
                        }
                    }
                    if r.clicked {
                        choose = Some(i);
                    }
                    let node = ui.access(&r, Role::RadioButton, name);
                    node.position = Some((i as u32 + 1, count as u32));
                    ui.tooltip(&r, name);
                    ids.push(id);
                    rects.push(rect);
                    out = Some(match out.take() {
                        Some(prev) => prev.union(r),
                        None => r,
                    });
                }
            });
        });
        self.ctx.theme.item_spacing = saved;
        // A line between options on a row, and round the whole switch
        for pair in rects.windows(2) {
            if (pair[1].min.y - pair[0].min.y).abs() < 0.5 {
                self.paint_rect(Rect::from_min_size(pair[1].min, vec2(1.0, pair[1].height())), line, 0.0);
            }
        }
        let mut out = out.unwrap_or_default();
        if !rects.is_empty() {
            self.set_access_rect(group, out.rect);
            let radius = self.theme().radius;
            self.paint_stroke(out.rect, line, radius, 1.0);
        }
        if let Some(i) = choose
            && i != *selected
        {
            *selected = i;
            out.changed = true;
            // (Focus follows the choice made from the keyboard, as Web UI's does)
            if let Some(id) = ids.get(i)
                && ids.iter().any(|id| self.ctx.has_focus(*id))
            {
                self.ctx.request_focus(*id);
            }
        }
        for (i, id) in ids.into_iter().enumerate() {
            if let Some(n) = self.access_get(id) {
                n.toggled = Some((*selected == i).into());
                n.selected = Some(*selected == i);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use crate::access::Role;
    use crate::geom::vec2;
    use crate::input::Key;
    use crate::Harness;

    const NAMES: [&str; 3] = ["Thin", "Regular", "Thick"];

    fn harness() -> Harness<'static, (usize, usize)> {
        let mut h = Harness::new_state(|ui, s: &mut (usize, usize)| {
            if ui.segmented_pictures("Stroke", &mut s.0, &NAMES, vec2(36.0, 32.0), |_, _, _, _| {}).changed() {
                s.1 += 1;
            }
        }, (1, 0));
        h.set_size(vec2(400.0, 200.0));
        h.step();
        h
    }

    #[test]
    fn a_picture_switch_chooses_the_option_clicked_and_says_which_is_chosen() {
        let mut h = harness();
        assert_eq!(h.get(Role::RadioButton, "Regular").selected, Some(true));
        assert!(h.query(Role::RadioGroup, "Stroke").is_some());
        h.click(Role::RadioButton, "Thick").step();
        assert_eq!(*h.state(), (2, 1));
        assert_eq!(h.get(Role::RadioButton, "Thick").selected, Some(true));
        assert_eq!(h.get(Role::RadioButton, "Regular").selected, Some(false));
        // The one chosen again changes nothing
        h.click(Role::RadioButton, "Thick").step();
        assert_eq!(h.state().1, 1);
    }

    #[test]
    fn the_arrows_home_and_end_choose_from_the_keyboard() {
        let mut h = harness();
        h.focus(Role::RadioButton, "Regular").step();
        h.press(Key::Right).step();
        assert_eq!(h.state().0, 2);
        h.press(Key::Right).step();
        assert_eq!(h.state().0, 0);
        h.press(Key::End).step();
        assert_eq!(h.state().0, 2);
        h.press(Key::Home).step();
        assert_eq!(h.state().0, 0);
        h.press(Key::Left).step();
        assert_eq!(h.state().0, 2);
    }
}
