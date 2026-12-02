//! Dropdowns and tooltips: drawn above everything else.

use crate::context::{CursorIcon, Id};
use crate::geom::{Rect, vec2};
use crate::paint::LayerId;
use crate::ui::{Direction, Response, Sense, Ui};

impl Ui<'_> {
    /// Runs `f` in a popup layer at `rect` (on top of everything, not clipped by this UI).
    /// The area is recorded so widgets under it ignore the pointer next frame.
    pub(crate) fn popup_ui<R>(&mut self, rect: Rect, f: impl FnOnce(&mut Ui) -> R) -> (R, Rect) {
        let theme = self.theme().clone();
        let bg = self.ctx.painter.placeholder(LayerId::Popup, Rect::EVERYTHING);
        let pad = 4.0;
        let inner = Rect::from_min_max(rect.min + vec2(pad, pad), vec2(rect.max.x - pad, rect.min.y + 1e5));
        let (r, used) = {
            let mut child = self.child_ui(inner, Direction::Vertical);
            child.layer = LayerId::Popup;
            child.clip = Rect::EVERYTHING;
            let r = f(&mut child);
            (r, child.used_rect())
        };
        let frame = Rect::from_min_max(rect.min, vec2(rect.max.x, used.max.y.max(rect.min.y) + pad));
        self.ctx.painter.fill_placeholder(LayerId::Popup, bg, frame, theme.popup_bg, theme.radius);
        self.ctx.painter.rect_stroke(LayerId::Popup, Rect::EVERYTHING, frame, theme.separator, theme.radius, 1.0);
        self.ctx.memory.popup_rects.push(frame);
        (r, frame)
    }

    /// A dropdown choosing one of `options`; sets `selected` when one is picked.
    pub fn combo(&mut self, text: &str, selected: &mut usize, options: &[&str]) -> Response {
        let theme = self.theme().clone();
        let field = self.labeled_row(text);
        let id = self.next_id();
        let popup_id: Id = id.with("popup");
        let mut r = self.interact(field, id, Sense::CLICK);
        let open = self.ctx.memory.open_popup == Some(popup_id);
        if r.clicked {
            self.ctx.memory.open_popup = if open { None } else { Some(popup_id) };
        }
        let v = self.visuals_for(&theme.button, &r);
        self.paint_rect(field, v.bg, theme.radius);
        let current = options.get(*selected).copied().unwrap_or("");
        let g = self.layout_text(current, theme.text_size, None);
        let saved = self.clip;
        self.clip = self.clip.intersect(&field.expand(-2.0));
        self.paint_galley(vec2(field.min.x + theme.button_padding.x, field.center().y - g.size.y * 0.5), &g, v.text);
        self.clip = saved;
        let a = theme.text_size * 0.45;
        let tri = Rect::from_min_size(vec2(field.max.x - a - 8.0, field.center().y - a * 0.5), vec2(a, a));
        self.ctx.painter.triangle(self.layer, self.clip, tri, v.text, true);
        if r.hovered && r.enabled {
            self.set_cursor_icon(CursorIcon::PointingHand);
        }
        if self.ctx.memory.open_popup == Some(popup_id) {
            let rect = Rect::from_min_size(vec2(field.min.x, field.max.y + 2.0), vec2(field.width(), 0.0));
            let mut picked = None;
            let (_, frame) = self.popup_ui(rect, |ui| {
                for (i, o) in options.iter().enumerate() {
                    let style = if i == *selected { ui.theme().button_on } else { ui.theme().button };
                    if ui.button_with(o, &style, Some(f32::INFINITY)).clicked {
                        picked = Some(i);
                    }
                }
            });
            if let Some(i) = picked {
                if i != *selected {
                    *selected = i;
                    r.changed = true;
                }
                self.ctx.memory.open_popup = None;
            } else if self.ctx.input.primary.pressed {
                let p = self.ctx.input.pointer.unwrap_or_default();
                if !frame.contains(p) && !field.contains(p) {
                    self.ctx.memory.open_popup = None;
                }
            }
        }
        r
    }

    /// Shows `text` near the pointer once it has rested on `response`'s widget a moment.
    pub fn tooltip(&mut self, response: &Response, text: &str) {
        let mem = &self.ctx.memory;
        let rested = mem.hovered == Some(response.id) && self.ctx.input.time - mem.hovered_since >= self.ctx.theme.tooltip_delay;
        if !response.hovered || !rested {
            return;
        }
        let theme = self.theme().clone();
        let Some(p) = self.ctx.input.pointer else { return };
        let g = self.layout_text(text, theme.small_text_size + 1.0, Some(280.0));
        let pad = 6.0;
        let r = Rect::from_min_size(p + vec2(14.0, 18.0), g.size + vec2(pad * 2.0, pad * 2.0));
        self.ctx.painter.rect(LayerId::Tooltip, Rect::EVERYTHING, r, theme.tooltip_bg, theme.radius);
        self.ctx.painter.rect_stroke(LayerId::Tooltip, Rect::EVERYTHING, r, theme.separator, theme.radius, 1.0);
        self.ctx.painter.text(LayerId::Tooltip, Rect::EVERYTHING, r.min + vec2(pad, pad), &g, theme.text);
    }
}

#[cfg(test)]
mod tests {
    use crate::geom::vec2;
    use crate::testing::Driver;

    const OPTIONS: [&str; 3] = ["Low", "Medium", "High"];

    #[test]
    fn a_dropdown_opens_and_sets_the_option_picked() {
        let mut d = Driver::new();
        let mut quality = 0usize;
        let field = d.idle(|ui| ui.combo("Quality", &mut quality, &OPTIONS));
        d.click(field.rect.center(), |ui| ui.combo("Quality", &mut quality, &OPTIONS));
        assert!(d.ctx.memory.open_popup.is_some());
        // The options are listed below it, a row each: the third
        let row = d.ctx.theme.row_height + d.ctx.theme.item_spacing.y;
        let at = vec2(field.rect.center().x, field.rect.max.y + 2.0 + d.ctx.theme.group_padding + row * 2.5);
        let r = d.click(at, |ui| ui.combo("Quality", &mut quality, &OPTIONS));
        assert_eq!(quality, 2);
        assert!(r.changed());
        assert!(d.ctx.memory.open_popup.is_none(), "picking closes it");
    }

    #[test]
    fn a_click_outside_closes_the_dropdown_and_changes_nothing() {
        let mut d = Driver::new();
        let mut quality = 1usize;
        let field = d.idle(|ui| ui.combo("Quality", &mut quality, &OPTIONS));
        d.click(field.rect.center(), |ui| ui.combo("Quality", &mut quality, &OPTIONS));
        d.click(vec2(295.0, 295.0), |ui| ui.combo("Quality", &mut quality, &OPTIONS));
        assert!(d.ctx.memory.open_popup.is_none());
        assert_eq!(quality, 1);
    }

    #[test]
    fn a_tooltip_shows_only_once_the_pointer_has_rested() {
        let mut d = Driver::new();
        let draw = |ui: &mut crate::Ui| {
            let r = ui.button("Save");
            ui.tooltip(&r, "Saves the project");
            r
        };
        let r = d.idle(draw);
        d.hover(r.rect.center(), draw);
        let (_, early) = d.frame(Default::default(), draw);
        // Time passes with the pointer still
        d.time += d.ctx.theme.tooltip_delay;
        let (_, rested) = d.frame(Default::default(), draw);
        assert!(rested.quads.len() > early.quads.len(), "the tooltip is drawn");
        assert!(rested.needs_repaint);
    }
}
