//! Colour editing: a swatch that opens a saturation/value square, hue bar and alpha slider.

use crate::context::{CursorIcon, Id};
use crate::geom::{Color, Rect, hsv_to_rgb, rgb_to_hsv, vec2};
use crate::paint::{Quad, TextureId, kind};
use crate::ui::{Response, Sense, Ui};

/// Hue kept while editing (it's lost from RGB when saturation or value reach 0).
#[derive(Default, Clone, Copy)]
struct HsvState {
    hsv: [f32; 3],
    /// The colour the hue was taken from: when the value changes elsewhere, re-derive it.
    from: [f32; 4],
}

impl Ui<'_> {
    /// A colour swatch labelled `text`; clicking it opens a picker. Edits `rgba` (0..1).
    pub fn color_edit(&mut self, rgba: &mut [f32; 4], text: &str) -> Response {
        let theme = self.theme().clone();
        let field = self.labeled_row(text);
        let id = self.next_id();
        let popup_id: Id = id.with("popup");
        let mut r = self.interact(field, id, Sense::CLICK);
        if r.clicked {
            let open = self.ctx.memory.open_popup == Some(popup_id);
            self.ctx.memory.open_popup = if open { None } else { Some(popup_id) };
        }
        self.paint_checker(field, theme.radius);
        self.paint_rect(field, Color(*rgba), theme.radius);
        self.paint_stroke(field, if r.hovered { theme.strong_text.alpha(0.5) } else { theme.separator }, theme.radius, 1.0);
        if r.hovered {
            self.set_cursor_icon(CursorIcon::PointingHand);
        }
        if self.ctx.memory.open_popup != Some(popup_id) {
            return r;
        }
        let mut st = *self.ctx.state::<HsvState>(id);
        if st.from != *rgba {
            st.hsv = rgb_to_hsv([rgba[0], rgba[1], rgba[2]]);
            if st.from == [0.0; 4] && st.hsv[1] == 0.0 {
                st.hsv[0] = 0.0;
            }
        }
        let w = field.width().max(180.0);
        let rect = Rect::from_min_size(vec2(field.max.x - w, field.max.y + 2.0), vec2(w, 0.0));
        let mut changed = false;
        let (_, frame) = self.popup_ui(rect, |ui| {
            let full = ui.available_width();
            let sv_rect = ui.allocate(vec2(full - 28.0, 120.0));
            let hue_rect = Rect::from_min_size(vec2(sv_rect.max.x + 8.0, sv_rect.min.y), vec2(20.0, 120.0));
            let sv = ui.interact(sv_rect, id.with("sv"), Sense::DRAG);
            let hue = ui.interact(hue_rect, id.with("hue"), Sense::DRAG);
            if let Some(p) = ui.ctx.input.pointer {
                if sv.is_pointer_down || sv.pressed {
                    st.hsv[1] = ((p.x - sv_rect.min.x) / sv_rect.width()).clamp(0.0, 1.0);
                    st.hsv[2] = 1.0 - ((p.y - sv_rect.min.y) / sv_rect.height()).clamp(0.0, 1.0);
                    changed = true;
                }
                if hue.is_pointer_down || hue.pressed {
                    st.hsv[0] = ((p.y - hue_rect.min.y) / hue_rect.height()).clamp(0.0, 0.9999);
                    changed = true;
                }
            }
            let (layer, clip) = (ui.layer, ui.clip);
            ui.ctx.painter.quad(layer, clip, TextureId::FONT, Quad {
                rect: [sv_rect.min.x, sv_rect.min.y, sv_rect.max.x, sv_rect.max.y],
                color: [st.hsv[0], 0.0, 0.0, 1.0],
                radius: 3.0,
                kind: kind::SV_SQUARE,
                ..Default::default()
            });
            ui.ctx.painter.quad(layer, clip, TextureId::FONT, Quad {
                rect: [hue_rect.min.x, hue_rect.min.y, hue_rect.max.x, hue_rect.max.y],
                color: [1.0; 4],
                radius: 3.0,
                kind: kind::HUE_BAR,
                ..Default::default()
            });
            // Markers
            let m = vec2(sv_rect.min.x + st.hsv[1] * sv_rect.width(), sv_rect.min.y + (1.0 - st.hsv[2]) * sv_rect.height());
            ui.paint_stroke(Rect::from_min_size(m - vec2(5.0, 5.0), vec2(10.0, 10.0)), Color::WHITE, 5.0, 1.5);
            let hy = hue_rect.min.y + st.hsv[0] * hue_rect.height();
            ui.paint_stroke(Rect::from_min_max(vec2(hue_rect.min.x - 2.0, hy - 2.0), vec2(hue_rect.max.x + 2.0, hy + 2.0)), Color::WHITE, 2.0, 1.5);
            let mut a = rgba[3];
            if ui.slider(&mut a, 0.0..=1.0, "Alpha").changed {
                rgba[3] = a;
                changed = true;
            }
        });
        if changed {
            let [rr, gg, bb] = hsv_to_rgb(st.hsv[0], st.hsv[1], st.hsv[2]);
            *rgba = [rr, gg, bb, rgba[3]];
            r.changed = true;
        }
        st.from = *rgba;
        *self.ctx.state::<HsvState>(id) = st;
        if self.ctx.input.primary.pressed && !r.pressed {
            let p = self.ctx.input.pointer.unwrap_or_default();
            if !frame.contains(p) && !field.contains(p) {
                self.ctx.memory.open_popup = None;
            }
        }
        r
    }
}

#[cfg(test)]
mod tests {
    use crate::geom::vec2;
    use crate::testing::Driver;

    #[test]
    fn the_swatch_opens_a_picker_whose_square_sets_the_colour() {
        let mut d = Driver::new();
        let mut rgba = [1.0, 0.0, 0.0, 1.0];
        let swatch = d.idle(|ui| ui.color_edit(&mut rgba, "Colour"));
        assert!(d.ctx.memory.open_popup.is_none());
        d.click(swatch.rect.center(), |ui| ui.color_edit(&mut rgba, "Colour"));
        assert!(d.ctx.memory.open_popup.is_some(), "the picker is open");
        // The square is the picker's first 120 points, inside its padding: near its bottom left
        // is black
        let picker = d.ctx.memory.popup_rects.first().copied().unwrap();
        // (It changes as the button goes down, as a drag does)
        d.click(vec2(picker.min.x + 10.0, picker.min.y + 115.0), |ui| ui.color_edit(&mut rgba, "Colour"));
        assert!(rgba[0] < 0.2 && rgba[1] < 0.2 && rgba[2] < 0.2, "dark: {rgba:?}");
        assert_eq!(rgba[3], 1.0, "its alpha kept");
        // A click elsewhere closes it
        d.click(vec2(290.0, 290.0), |ui| ui.color_edit(&mut rgba, "Colour"));
        assert!(d.ctx.memory.open_popup.is_none());
    }
}
