//! Text, buttons and toggles.

use crate::context::CursorIcon;
use crate::geom::{Color, Rect, Vec2, vec2};
use crate::paint::{TextureId, kind};
use crate::theme::{ButtonStyle, WidgetVisuals};
use crate::ui::{Response, Sense, Ui};

impl Ui<'_> {
    // --- Text -------------------------------------------------------------------------

    fn text_widget(&mut self, text: &str, size: f32, color: Color, wrap: bool) -> Response {
        let wrap_w = if wrap { Some(self.available_width()) } else { None };
        let galley = self.layout_text(text, size, wrap_w);
        let rect = self.allocate(galley.size);
        self.paint_galley(rect.min, &galley, color);
        let id = self.next_id();
        self.interact(rect, id, Sense::HOVER)
    }

    /// Text in the normal colour, on one line.
    pub fn label(&mut self, text: &str) -> Response {
        let (s, c) = (self.theme().text_size, self.theme().text);
        self.text_widget(text, s, c, false)
    }
    /// Text that wraps to the available width.
    pub fn wrapped_label(&mut self, text: &str) -> Response {
        let (s, c) = (self.theme().text_size, self.theme().text);
        self.text_widget(text, s, c, true)
    }
    pub fn colored_label(&mut self, color: Color, text: &str) -> Response {
        let s = self.theme().text_size;
        self.text_widget(text, s, color, false)
    }
    pub fn heading(&mut self, text: &str) -> Response {
        let (s, c) = (self.theme().heading_size, self.theme().strong_text);
        self.text_widget(text, s, c, false)
    }
    /// Smaller, dimmer text (hints, units, captions).
    pub fn small(&mut self, text: &str) -> Response {
        let (s, c) = (self.theme().small_text_size, self.theme().weak_text);
        self.text_widget(text, s, c, true)
    }
    /// Dimmer text at the normal size.
    pub fn weak(&mut self, text: &str) -> Response {
        let (s, c) = (self.theme().text_size, self.theme().weak_text);
        self.text_widget(text, s, c, true)
    }

    /// A thin line across the available width.
    pub fn separator(&mut self) {
        let c = self.theme().separator;
        let r = self.allocate(vec2(f32::INFINITY, 5.0));
        let y = r.center().y.floor();
        self.paint_rect(Rect::from_min_max(vec2(r.min.x, y), vec2(r.max.x, y + 1.0)), c, 0.0);
    }

    // --- Buttons ----------------------------------------------------------------------

    pub(crate) fn visuals_for(&self, style: &ButtonStyle, r: &Response) -> WidgetVisuals {
        if !r.enabled {
            style.disabled
        } else if r.is_pointer_down || r.pressed {
            style.active
        } else if r.hovered {
            style.hovered
        } else {
            style.idle
        }
    }

    /// A button sized to its text in `style`; `width` overrides the width
    /// (`f32::INFINITY` = the rest of the row).
    pub fn button_with(&mut self, text: &str, style: &ButtonStyle, width: Option<f32>) -> Response {
        let theme = self.theme();
        let (pad, h, size, radius) = (theme.button_padding, theme.row_height, theme.text_size, theme.radius);
        let galley = self.layout_text(text, size, None);
        let w = width.unwrap_or(galley.size.x + pad.x * 2.0);
        let rect = self.allocate(vec2(w, h.max(galley.size.y + pad.y * 2.0)));
        let id = self.next_id();
        let r = self.interact(rect, id, Sense::CLICK);
        let v = self.visuals_for(style, &r);
        self.paint_rect(rect, v.bg, radius);
        self.paint_stroke(rect, v.border, radius, 1.0);
        let pos = vec2(rect.center().x - galley.size.x * 0.5, rect.center().y - galley.size.y * 0.5);
        self.paint_galley(pos, &galley, v.text);
        if r.hovered && r.enabled {
            self.set_cursor_icon(CursorIcon::PointingHand);
        }
        r
    }

    pub fn button(&mut self, text: &str) -> Response {
        let style = self.theme().button;
        self.button_with(text, &style, None)
    }

    /// A button with smaller text and padding.
    pub fn small_button(&mut self, text: &str) -> Response {
        let saved = (self.ctx.theme.text_size, self.ctx.theme.button_padding, self.ctx.theme.row_height);
        self.ctx.theme.text_size = saved.0 - 2.0;
        self.ctx.theme.button_padding = vec2(5.0, 2.0);
        self.ctx.theme.row_height = saved.2 - 4.0;
        let r = self.button(text);
        (self.ctx.theme.text_size, self.ctx.theme.button_padding, self.ctx.theme.row_height) = saved;
        r
    }

    /// A button drawn as switched on or off (tabs, segments, list rows).
    pub fn selectable(&mut self, selected: bool, text: &str) -> Response {
        let style = if selected { self.theme().button_on } else { self.theme().button };
        self.button_with(text, &style, None)
    }

    /// One of `options` as a row of joined buttons; sets `selected` when one is clicked.
    pub fn segmented(&mut self, selected: &mut usize, options: &[&str]) -> Response {
        let mut out: Option<Response> = None;
        self.horizontal_wrapped(|ui| {
            for (i, o) in options.iter().enumerate() {
                let mut r = ui.selectable(*selected == i, o);
                if r.clicked && *selected != i {
                    *selected = i;
                    r.changed = true;
                }
                out = Some(match out {
                    Some(prev) => prev.union(r),
                    None => r,
                });
            }
        });
        out.unwrap_or_default()
    }

    fn check_like(&mut self, value: &mut bool, text: &str, switch: bool) -> Response {
        let theme = self.theme().clone();
        let h = theme.row_height;
        let galley = self.layout_text(text, theme.text_size, None);
        let box_w = if switch { h * 1.5 } else { h * 0.72 };
        let gap = if text.is_empty() { 0.0 } else { theme.item_spacing.x };
        let rect = self.allocate(vec2(box_w + gap + galley.size.x, h));
        let id = self.next_id();
        let mut r = self.interact(rect, id, Sense::CLICK);
        if r.clicked {
            *value = !*value;
            r.changed = true;
        }
        let hover = r.hovered && r.enabled;
        let cy = rect.center().y;
        if switch {
            let track = Rect::from_min_size(vec2(rect.min.x, cy - h * 0.32), vec2(box_w, h * 0.64));
            let on_bg = if r.enabled { theme.accent } else { theme.accent.lerp(Color::BLACK, 0.5) };
            let bg = if *value { on_bg } else { theme.field_bg };
            self.paint_rect(track, if hover { bg.lerp(Color::WHITE, 0.08) } else { bg }, track.height() * 0.5);
            self.paint_stroke(track, theme.separator, track.height() * 0.5, 1.0);
            let k = track.height() - 6.0;
            let kx = if *value { track.max.x - 3.0 - k } else { track.min.x + 3.0 };
            self.paint_rect(Rect::from_min_size(vec2(kx, track.min.y + 3.0), vec2(k, k)), theme.strong_text, k * 0.5);
        } else {
            let b = Rect::from_min_size(vec2(rect.min.x, cy - box_w * 0.5), vec2(box_w, box_w));
            self.paint_rect(b, if hover { theme.field_bg_hovered } else { theme.field_bg }, theme.radius * 0.7);
            self.paint_stroke(b, if *value { theme.accent } else { theme.separator }, theme.radius * 0.7, 1.0);
            if *value {
                self.paint_rect(b.expand(-4.0), theme.accent, theme.radius * 0.5);
            }
        }
        let color = if r.enabled { theme.text } else { theme.weak_text };
        self.paint_galley(vec2(rect.min.x + box_w + gap, cy - galley.size.y * 0.5), &galley, color);
        if hover {
            self.set_cursor_icon(CursorIcon::PointingHand);
        }
        r
    }

    /// A checkbox with a label; flips `value` when clicked.
    pub fn checkbox(&mut self, value: &mut bool, text: &str) -> Response {
        self.check_like(value, text, false)
    }

    /// An on/off switch with a label; flips `value` when clicked.
    pub fn toggle(&mut self, value: &mut bool, text: &str) -> Response {
        self.check_like(value, text, true)
    }

    /// A radio button drawn as selected or not; act on `clicked()`.
    pub fn radio(&mut self, selected: bool, text: &str) -> Response {
        let theme = self.theme().clone();
        let h = theme.row_height;
        let galley = self.layout_text(text, theme.text_size, None);
        let d = h * 0.7;
        let rect = self.allocate(vec2(d + theme.item_spacing.x + galley.size.x, h));
        let id = self.next_id();
        let r = self.interact(rect, id, Sense::CLICK);
        let cy = rect.center().y;
        let c = Rect::from_min_size(vec2(rect.min.x, cy - d * 0.5), vec2(d, d));
        self.paint_rect(c, if r.hovered { theme.field_bg_hovered } else { theme.field_bg }, d * 0.5);
        self.paint_stroke(c, if selected { theme.accent } else { theme.separator }, d * 0.5, 1.0);
        if selected {
            self.paint_rect(c.expand(-d * 0.27), theme.accent, d);
        }
        self.paint_galley(vec2(c.max.x + theme.item_spacing.x, cy - galley.size.y * 0.5), &galley, theme.text);
        r
    }

    /// A radio button that sets `current` to `value` when clicked.
    pub fn radio_value<T: PartialEq + Clone>(&mut self, current: &mut T, value: T, text: &str) -> Response {
        let mut r = self.radio(*current == value, text);
        if r.clicked && *current != value {
            *current = value;
            r.changed = true;
        }
        r
    }

    /// A registered texture (see `UiRenderer::register_texture`) at `size` points.
    pub fn image(&mut self, texture: TextureId, size: Vec2) -> Response {
        let rect = self.allocate(size);
        self.ctx.painter.image(self.layer, self.clip, texture, rect, Rect::from_min_max(vec2(0.0, 0.0), vec2(1.0, 1.0)), Color::WHITE);
        let id = self.next_id();
        self.interact(rect, id, Sense::HOVER)
    }

    /// A checkerboard behind see-through colours (used by colour swatches).
    pub(crate) fn paint_checker(&mut self, r: Rect, radius: f32) {
        self.ctx.painter.quad(self.layer, self.clip, TextureId::FONT, crate::paint::Quad {
            rect: [r.min.x, r.min.y, r.max.x, r.max.y],
            radius,
            kind: kind::CHECKER,
            ..Default::default()
        });
    }
}

#[cfg(test)]
mod tests {
    use crate::geom::vec2;
    use crate::testing::Driver;

    #[test]
    fn a_button_says_it_was_clicked_once_released() {
        let mut d = Driver::new();
        let r = d.idle(|ui| ui.button("Save"));
        assert!(r.rect.width() > 20.0 && !r.clicked());
        assert!(d.click(r.rect.center(), |ui| ui.button("Save")).clicked());
        assert!(!d.idle(|ui| ui.button("Save")).clicked(), "only once");
        // A click beside it isn't one
        assert!(!d.click(r.rect.max + vec2(50.0, 50.0), |ui| ui.button("Save")).clicked());
    }

    #[test]
    fn a_disabled_button_cant_be_clicked() {
        let mut d = Driver::new();
        let r = d.idle(|ui| ui.add_enabled(false, |ui| ui.button("Save")));
        assert!(!r.enabled);
        assert!(!d.click(r.rect.center(), |ui| ui.add_enabled(false, |ui| ui.button("Save"))).clicked());
    }

    #[test]
    fn checkboxes_and_switches_flip_when_clicked() {
        let mut d = Driver::new();
        let (mut checked, mut on) = (false, true);
        let (a, b) = d.idle(|ui| (ui.checkbox(&mut checked, "Enabled"), ui.toggle(&mut on, "Shadows")));
        let r = d.click(a.rect.center(), |ui| {
            let r = ui.checkbox(&mut checked, "Enabled");
            ui.toggle(&mut on, "Shadows");
            r
        });
        assert!(checked && r.changed());
        d.click(b.rect.center(), |ui| {
            ui.checkbox(&mut checked, "Enabled");
            ui.toggle(&mut on, "Shadows")
        });
        assert!(checked && !on);
    }

    #[test]
    fn radios_and_segments_choose_the_one_clicked() {
        let mut d = Driver::new();
        let mut size = 0usize;
        let second = d.idle(|ui| {
            ui.radio_value(&mut size, 0, "Small");
            ui.radio_value(&mut size, 1, "Large")
        });
        let r = d.click(second.rect.center(), |ui| {
            ui.radio_value(&mut size, 0, "Small");
            ui.radio_value(&mut size, 1, "Large")
        });
        assert!(size == 1 && r.changed());
        let mut tool = 0usize;
        let row = d.idle(|ui| ui.segmented(&mut tool, &["Size", "Move", "Rotate"]));
        let r = d.click(vec2(row.rect.max.x - 5.0, row.rect.center().y), |ui| ui.segmented(&mut tool, &["Size", "Move", "Rotate"]));
        assert!(tool == 2 && r.changed());
    }

    #[test]
    fn labels_take_their_texts_room_and_wrap_to_the_width() {
        let mut d = Driver::new();
        let long = "Proportional text from a real font, wrapped to the panel's width";
        let one = d.idle(|ui| ui.label(long));
        let wrapped = d.idle(|ui| ui.vertical_sized(120.0, |ui| ui.wrapped_label(long)));
        assert!(one.rect.width() > 120.0);
        assert!(wrapped.rect.width() <= 121.0 && wrapped.rect.height() > one.rect.height() * 2.0);
        let heading = d.idle(|ui| ui.heading("Lights"));
        let small = d.idle(|ui| ui.small("Lights"));
        assert!(heading.rect.height() > small.rect.height());
    }
}
