//! Colour editing: a swatch that opens a saturation/value square, hue bar and alpha slider.
//!
//! From the keyboard (Tab reaches each): on the square, Left and Right change the saturation and
//! Up and Down the brightness; on the hue bar, the arrows change the hue (Shift for finer steps).
//! A screen reader finds each as a slider, and can set them.

use crate::access::{AccessAction, Numeric, Role};
use crate::context::{CursorIcon, Id};
use crate::geom::{Color, Rect, hsv_to_rgb, rgb_to_hsv, vec2};
use crate::input::{InputEvent, Key};
use crate::paint::{Quad, TextureId, kind};
use crate::ui::{Response, Sense, Ui, finite_or};

/// Hue kept while editing (it's lost from RGB when saturation or value reach 0).
#[derive(Default, Clone, Copy)]
struct HsvState {
    hsv: [f32; 3],
    /// The colour the hue was taken from: when the value changes elsewhere, re-derive it.
    from: [f32; 4],
    /// How tall the picker's content was as last drawn (taller than the room, it scrolls).
    content: f32,
}

impl Ui<'_> {
    /// A colour swatch labelled `text`; clicking it opens a picker. Edits `rgba` (0..1).
    pub fn color_edit(&mut self, rgba: &mut [f32; 4], text: &str) -> Response {
        let field = self.labeled_row(text);
        self.color_field(field, rgba, text)
    }

    /// A colour swatch `size` big, with no label drawn (`text` names it to screen readers), that
    /// opens the same picker: for a row that draws its own label, as Web UI's `<input type="color">`
    /// at the end of a row.
    pub fn color_swatch(&mut self, rgba: &mut [f32; 4], text: &str, size: crate::geom::Vec2) -> Response {
        let field = self.allocate(size);
        self.color_field(field, rgba, text)
    }

    fn color_field(&mut self, field: Rect, rgba: &mut [f32; 4], text: &str) -> Response {
        let theme = self.theme().clone();
        let id = self.next_id();
        let popup_id: Id = id.with("popup");
        // Escape closes the picker as it does a dropdown's list (not the dialog it's in): here
        // with focus on the swatch or nowhere, and after the picker's content with focus in it,
        // so a value being typed in takes it first (to cancel the typing)
        self.popup_escape_first(id, popup_id, false);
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
        // (Before the picker is drawn, so the frame closing it draws none)
        self.popup_escape(id, popup_id, false);
        let open = self.ctx.memory.open_popup == Some(popup_id);
        let hex = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        let node = self.access(&r, Role::ColorWell, text);
        node.value = Some(format!("#{:02x}{:02x}{:02x}{:02x}", hex(rgba[0]), hex(rgba[1]), hex(rgba[2]), hex(rgba[3])));
        node.expanded = Some(open);
        if !open {
            return r;
        }
        let mut st = *self.ctx.state::<HsvState>(id);
        if st.from != *rgba {
            // (From the app's colour with what isn't a finite number taken as 0: a hue of NaN
            // would make every colour picked NaN)
            let c = rgba.map(|v| finite_or(v, 0.0));
            st.hsv = rgb_to_hsv([c[0], c[1], c[2]]);
            if st.from == [0.0; 4] && st.hsv[1] == 0.0 {
                st.hsv[0] = 0.0;
            }
        }
        let w = field.width().max(180.0);
        // Below the swatch, or above it when it doesn't fit below and there's more room there
        // (2026-12-03: as a dropdown, kept inside the window); taller than the room, it scrolls,
        // as a dropdown's list does (2026-12-03: in a short window its Alpha slider was past the
        // window's bottom, out of reach)
        let (pad, margin) = (super::popup::POPUP_PAD, 4.0);
        let content = if st.content > 0.0 { st.content } else { 120.0 + theme.item_spacing.y + theme.row_height };
        // (From the window's top or bottom when the swatch is scrolled out of it there)
        let window = self.ctx.window_rect().unwrap_or(Rect::EVERYTHING);
        let (from_below, from_above) = super::popup::popup_anchors(field, window);
        let below = window.max.y - margin - from_below - pad * 2.0;
        let above = from_above - margin - window.min.y - pad * 2.0;
        let down = content <= below || below >= above;
        let height = content.min(if down { below } else { above }).max(theme.row_height);
        let scrolls = content > height + 0.5;
        let top = if down { from_below } else { from_above - height - pad * 2.0 };
        // (Right-aligned to the swatch, kept in the window across too: in a narrow pane at its
        // left, it would start past the window's left edge)
        let x = (field.max.x - w).min(window.max.x - w).max(window.min.x);
        let rect = Rect::from_min_size(vec2(x, top), vec2(w, 0.0));
        let mut changed = false;
        let stops = self.ctx.memory.focus_order.len();
        // (Its parts keep their ids whether it scrolls or not, so focus on one stays)
        let opened = r.clicked;
        let ((_, measured), frame) = self.with_access_parent(id, |ui| ui.popup_ui_from(popup_id, rect, field.center(), |ui| super::dialog::scroll_capped(ui, popup_id.with("scroll"), height, scrolls, opened, |ui| {
            let full = ui.available_width();
            let sv_rect = ui.allocate(vec2(full - 28.0, 120.0));
            let hue_rect = Rect::from_min_size(vec2(sv_rect.max.x + 8.0, sv_rect.min.y), vec2(20.0, 120.0));
            // (Tab stops, changed with the arrows: with the pointer alone, no colour could be picked from the
            // keyboard or by a screen reader, only its alpha)
            let sv = ui.interact(sv_rect, id.with("sv"), Sense::DRAG_TAB);
            let hue = ui.interact(hue_rect, id.with("hue"), Sense::DRAG_TAB);
            let before = st.hsv;
            let m = ui.modifiers();
            // (With Alt, Ctrl or Command, the app's shortcuts)
            let plain = !(m.command || m.ctrl || m.alt);
            let step = if m.shift { 0.01 } else { 0.05 };
            let arrows = |e: &InputEvent| plain && matches!(e, InputEvent::Key(Key::Left | Key::Right | Key::Up | Key::Down));
            if sv.has_focus {
                while let Some(InputEvent::Key(k)) = ui.take_event(arrows) {
                    match k {
                        Key::Left => st.hsv[1] -= step,
                        Key::Right => st.hsv[1] += step,
                        Key::Up => st.hsv[2] += step,
                        _ => st.hsv[2] -= step,
                    }
                }
            }
            if hue.has_focus {
                while let Some(InputEvent::Key(k)) = ui.take_event(arrows) {
                    st.hsv[0] += if matches!(k, Key::Left | Key::Up) { -step } else { step };
                }
            }
            // A screen reader's: the square's saturation in percent, the hue in degrees
            let numbers = |a: &AccessAction| matches!(a, AccessAction::Increment | AccessAction::Decrement | AccessAction::SetNumber(_));
            for (part, at, scale) in [(sv.id, 1, 100.0), (hue.id, 0, 360.0)] {
                match ui.take_access_request(part, numbers) {
                    Some(AccessAction::Increment) => st.hsv[at] += 0.05,
                    Some(AccessAction::Decrement) => st.hsv[at] -= 0.05,
                    Some(AccessAction::SetNumber(n)) if n.is_finite() => st.hsv[at] = (n / scale) as f32,
                    _ => {}
                }
            }
            st.hsv = [finite_or(st.hsv[0], 0.0).clamp(0.0, 0.9999), finite_or(st.hsv[1], 0.0).clamp(0.0, 1.0), finite_or(st.hsv[2], 0.0).clamp(0.0, 1.0)];
            changed |= st.hsv != before;
            if let Some(p) = ui.ctx.input.pointer {
                // (Let go too: the pointer can move in the frame it's let go. Only the primary
                // button picks: a right click on them chooses nothing)
                if sv.primary_held() {
                    st.hsv[1] = ((p.x - sv_rect.min.x) / sv_rect.width()).clamp(0.0, 1.0);
                    st.hsv[2] = 1.0 - ((p.y - sv_rect.min.y) / sv_rect.height()).clamp(0.0, 1.0);
                    changed = true;
                }
                if hue.primary_held() {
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
            let percent = |v: f32| (v * 100.0).round();
            let node = ui.access(&sv, Role::Slider, "Saturation and brightness");
            node.value = Some(format!("Saturation {}%, brightness {}%", percent(st.hsv[1]), percent(st.hsv[2])));
            node.numeric = Some(Numeric { value: f64::from(st.hsv[1]) * 100.0, min: Some(0.0), max: Some(100.0), step: Some(5.0) });
            let node = ui.access(&hue, Role::Slider, "Hue");
            node.value = Some(format!("{}\u{b0}", (st.hsv[0] * 360.0).round()));
            node.numeric = Some(Numeric { value: f64::from(st.hsv[0]) * 360.0, min: Some(0.0), max: Some(360.0), step: Some(18.0) });
            let mut a = rgba[3];
            if ui.slider(&mut a, 0.0..=1.0, "Alpha").changed {
                rgba[3] = a;
                changed = true;
            }
        })));
        // (Drawn again when it's another height than it was placed by, or should start or stop
        // scrolling)
        self.ctx.output.needs_repaint |= (measured - content).abs() > 0.5;
        st.content = measured;
        self.popup_escape(id, popup_id, true);
        self.keep_popup_focus(popup_id.with("focus"), id, stops);
        if changed {
            let [rr, gg, bb] = hsv_to_rgb(st.hsv[0], st.hsv[1], st.hsv[2]);
            *rgba = [rr, gg, bb, finite_or(rgba[3], 1.0)];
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

    /// The secondary button on the picker's square or hue bar chooses nothing.
    #[test]
    fn a_right_click_in_the_picker_leaves_the_colour() {
        use crate::input::{ButtonState, UiInput};
        let mut d = Driver::new();
        let mut rgba = [1.0, 0.0, 0.0, 1.0];
        let swatch = d.idle(|ui| ui.color_edit(&mut rgba, "Colour"));
        d.click(swatch.rect.center(), |ui| ui.color_edit(&mut rgba, "Colour"));
        let picker = d.ctx.memory.popup_rects.first().copied().unwrap().1;
        // Near the square's bottom left (black), then on the hue bar at the picker's right
        for p in [vec2(picker.min.x + 10.0, picker.min.y + 115.0), vec2(picker.max.x - 18.0, picker.min.y + 80.0)] {
            d.hover(p, |ui| ui.color_edit(&mut rgba, "Colour"));
            d.frame(UiInput { pointer: Some(p), secondary: ButtonState { down: true, pressed: true, released: false }, ..Default::default() }, |ui| ui.color_edit(&mut rgba, "Colour"));
            d.frame(UiInput { pointer: Some(p + vec2(0.0, -20.0)), secondary: ButtonState { down: true, pressed: false, released: false }, ..Default::default() }, |ui| ui.color_edit(&mut rgba, "Colour"));
            d.frame(UiInput { pointer: Some(p + vec2(0.0, -20.0)), secondary: ButtonState { down: false, pressed: false, released: true }, ..Default::default() }, |ui| ui.color_edit(&mut rgba, "Colour"));
            assert_eq!(rgba, [1.0, 0.0, 0.0, 1.0], "at {p:?}");
        }
        assert!(d.ctx.memory.open_popup.is_some(), "still open");
    }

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
        let picker = d.ctx.memory.popup_rects.first().copied().unwrap().1;
        // (It changes as the button goes down, as a drag does)
        d.click(vec2(picker.min.x + 10.0, picker.min.y + 115.0), |ui| ui.color_edit(&mut rgba, "Colour"));
        assert!(rgba[0] < 0.2 && rgba[1] < 0.2 && rgba[2] < 0.2, "dark: {rgba:?}");
        assert_eq!(rgba[3], 1.0, "its alpha kept");
        // A click elsewhere closes it
        d.click(vec2(290.0, 290.0), |ui| ui.color_edit(&mut rgba, "Colour"));
        assert!(d.ctx.memory.open_popup.is_none());
    }

    /// A swatch with no label drawn is the size asked for, named for screen readers, and opens
    /// the same picker.
    #[test]
    fn a_bare_swatch_is_named_and_opens_the_picker() {
        let mut d = Driver::new();
        let mut rgba = [1.0, 0.0, 0.0, 1.0];
        let (swatch, out) = d.frame(Default::default(), |ui| ui.color_swatch(&mut rgba, "Primary", vec2(30.0, 20.0)));
        assert_eq!((swatch.rect.width(), swatch.rect.height()), (30.0, 20.0));
        assert!(out.access.nodes().iter().any(|n| n.label == "Primary" && n.role == crate::access::Role::ColorWell), "named");
        d.click(swatch.rect.center(), |ui| ui.color_swatch(&mut rgba, "Primary", vec2(30.0, 20.0)));
        assert!(d.ctx.memory.open_popup.is_some(), "the picker is open");
    }

    /// The pointer can move in the frame the button is let go, with no held frame since the
    /// press: the square and the hue take where it was let go.
    #[test]
    fn a_picker_let_go_in_the_frame_after_its_press_takes_the_move() {
        use crate::input::{ButtonState, UiInput};
        let press = ButtonState { down: true, pressed: true, released: false };
        let release = ButtonState { down: false, pressed: false, released: true };
        let mut d = Driver::new();
        let mut rgba = [1.0, 0.0, 0.0, 1.0];
        let swatch = d.idle(|ui| ui.color_edit(&mut rgba, "Colour"));
        d.click(swatch.rect.center(), |ui| ui.color_edit(&mut rgba, "Colour"));
        let picker = d.ctx.memory.popup_rects.first().copied().unwrap().1;
        // Pressed near the square's top right (red), let go near its bottom left (black)
        let (top_right, bottom_left) = (vec2(picker.min.x + 100.0, picker.min.y + 10.0), vec2(picker.min.x + 10.0, picker.min.y + 115.0));
        d.frame(UiInput { pointer: Some(top_right), primary: press, ..Default::default() }, |ui| ui.color_edit(&mut rgba, "Colour"));
        d.frame(UiInput { pointer: Some(bottom_left), primary: release, ..Default::default() }, |ui| ui.color_edit(&mut rgba, "Colour"));
        assert!(rgba[0] < 0.2 && rgba[1] < 0.2 && rgba[2] < 0.2, "dark: {rgba:?}");
        // The hue strip, right of the square: pressed at its top (red), let go halfway (cyan)
        let hue_x = picker.min.x + picker.width() - 12.0;
        d.frame(UiInput { pointer: Some(vec2(hue_x, picker.min.y + 10.0)), primary: press, ..Default::default() }, |ui| ui.color_edit(&mut rgba, "Colour"));
        let red = rgba;
        d.frame(UiInput { pointer: Some(vec2(hue_x, picker.min.y + 70.0)), primary: release, ..Default::default() }, |ui| ui.color_edit(&mut rgba, "Colour"));
        assert_ne!(rgba, red, "the hue moved");
    }

    /// The square and the hue bar are Tab stops changed with the arrows, and sliders a screen reader can set:
    /// a colour can be picked without the pointer (only its alpha could).
    #[test]
    fn a_colour_is_picked_from_the_keyboard_and_by_a_screen_reader() {
        use crate::access::{AccessAction, Role};
        use crate::input::Key;
        let mut h = crate::Harness::new_state(|ui, c: &mut [f32; 4]| {
            ui.color_edit(c, "Col");
        }, [1.0, 0.0, 0.0, 1.0]);
        h.focus(Role::ColorWell, "Col").press(Key::Enter);
        h.press(Key::Tab);
        assert_eq!(h.focused().map(|n| (n.role, n.label)), Some((Role::Slider, "Saturation and brightness".to_string())));
        // Left: less saturated (toward white); Down: darker
        h.press(Key::Left).press(Key::Left);
        let paler = *h.state();
        assert!(paler[0] == 1.0 && paler[1] > 0.05 && paler[1] == paler[2], "paler: {paler:?}");
        h.press(Key::Down);
        assert!(h.state()[0] < 1.0, "darker: {:?}", h.state());
        assert_eq!(h.get(Role::Slider, "Saturation and brightness").value.as_deref(), Some("Saturation 90%, brightness 95%"));
        // The hue bar, after it: from red on round the colours
        h.press(Key::Tab);
        assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("Hue"));
        h.press(Key::Down).press(Key::Down);
        let turned = *h.state();
        assert!(turned[1] > turned[2], "toward yellow: {turned:?}");
        assert_eq!(h.get(Role::Slider, "Hue").value.as_deref(), Some("36\u{b0}"));
        // A screen reader sets the hue to green, and the saturation to all of it
        h.request(Role::Slider, "Hue", AccessAction::SetNumber(120.0));
        h.request(Role::Slider, "Saturation and brightness", AccessAction::SetNumber(100.0));
        let green = *h.state();
        assert!(green[1] > 0.9 && green[0] < 0.01 && green[2] < 0.01, "green: {green:?}");
        assert_eq!(green[3], 1.0, "its alpha kept");
        assert_eq!(h.get(Role::ColorWell, "Col").expanded, Some(true), "still open");
    }

    #[test]
    fn a_picker_whose_swatch_is_no_longer_drawn_closes() {
        use crate::access::Role;
        let mut h = crate::harness::Harness::new_state(
            |ui, s: &mut ([f32; 4], bool)| {
                if s.1 {
                    ui.color_edit(&mut s.0, "Colour");
                }
            },
            ([1.0, 0.0, 0.0, 1.0], true),
        );
        h.click(Role::ColorWell, "Colour");
        assert_eq!(h.get(Role::ColorWell, "Colour").expanded, Some(true));
        h.state_mut().1 = false;
        h.step();
        h.state_mut().1 = true;
        h.step();
        assert_eq!(h.get(Role::ColorWell, "Colour").expanded, Some(false), "it doesn't pop up again");
    }

    #[test]
    fn a_colour_that_is_not_a_number_is_picked_as_one() {
        let mut d = Driver::new();
        let mut rgba = [f32::NAN, f32::INFINITY, 0.5, f32::NAN];
        let swatch = d.idle(|ui| ui.color_edit(&mut rgba, "Colour"));
        d.click(swatch.rect.center(), |ui| ui.color_edit(&mut rgba, "Colour"));
        let picker = d.ctx.memory.popup_rects.first().copied().unwrap().1;
        d.click(vec2(picker.min.x + 60.0, picker.min.y + 40.0), |ui| ui.color_edit(&mut rgba, "Colour"));
        assert!(rgba.iter().all(|c| c.is_finite()), "{rgba:?}");
    }

    #[test]
    fn escape_closes_the_picker_only_while_focus_is_on_it() {
        use crate::access::Role;
        use crate::input::{Key, Modifiers};
        let mut h = crate::Harness::new_state(|ui, s: &mut ([f32; 4], u32)| {
            ui.color_edit(&mut s.0, "Col");
            ui.button("Elsewhere");
            if ui.shortcut(Modifiers::NONE, Key::Escape) {
                s.1 += 1;
            }
        }, ([1.0, 0.0, 0.0, 1.0], 0u32));
        let open = |h: &crate::Harness<([f32; 4], u32)>| h.get(Role::ColorWell, "Col").expanded == Some(true);
        // On the swatch
        h.focus(Role::ColorWell, "Col").press(Key::Enter);
        assert!(open(&h));
        h.press(Key::Escape);
        assert!(!open(&h));
        assert_eq!(h.state().1, 0, "the picker had Escape");
        // In it: it closes, focus back on the swatch
        h.press(Key::Enter).press(Key::Tab).press(Key::Tab).press(Key::Tab);
        assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("Alpha"));
        h.press(Key::Escape);
        assert!(!open(&h));
        assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("Col"));
        assert_eq!(h.state().1, 0);
        // Opened with the pointer, nothing focused
        h.click(Role::ColorWell, "Col");
        assert!(open(&h));
        h.press(Key::Escape);
        assert!(!open(&h));
        assert_eq!(h.state().1, 0);
        // Focus elsewhere: Escape is for there
        h.click(Role::ColorWell, "Col");
        h.focus(Role::Button, "Elsewhere");
        h.press(Key::Escape);
        assert!(open(&h), "still open");
        assert_eq!(h.state().1, 1, "the app had Escape");
    }

    #[test]
    fn escape_in_a_picker_in_a_dialog_closes_only_the_picker() {
        use crate::access::Role;
        use crate::input::Key;
        let app = |ui: &mut crate::ui::Ui, s: &mut (bool, [f32; 4])| {
            if ui.button("Opener").clicked {
                s.0 = true;
            }
            let mut open = s.0;
            ui.dialog(&mut open, "D1", |ui| {
                ui.color_edit(&mut s.1, "Col");
            });
            s.0 = open;
        };
        let picker = |h: &crate::Harness<(bool, [f32; 4])>| h.query(Role::ColorWell, "Col").and_then(|n| n.expanded) == Some(true);
        for inside in [false, true] {
            let mut h = crate::Harness::new_state(app, (false, [1.0, 0.0, 0.0, 1.0]));
            h.focus(Role::Button, "Opener").press(Key::Enter);
            h.steps(2);
            assert!(h.state().0, "the dialog is open");
            h.focus(Role::ColorWell, "Col").press(Key::Enter);
            assert!(picker(&h));
            if inside {
                h.press(Key::Tab).press(Key::Tab).press(Key::Tab);
                assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("Alpha"));
            }
            h.press(Key::Escape);
            h.steps(2);
            assert!(h.state().0, "the dialog stays open (focus inside the picker: {inside})");
            assert!(!picker(&h), "the picker closed");
            assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("Col"));
            // Escape again closes the dialog
            h.press(Key::Escape);
            h.steps(2);
            assert!(!h.state().0);
            assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("Opener"));
        }
    }

    #[test]
    fn escape_then_enter_in_one_frame_closes_the_picker_and_opens_it_again() {
        use crate::access::Role;
        use crate::input::{InputEvent, Key, Modifiers};
        // (As the context gives them, a frame each, or all in one frame)
        for whole in [false, true] {
            let mut h = crate::Harness::new_state(|ui, c: &mut [f32; 4]| {
                ui.color_edit(c, "Col");
            }, [1.0, 0.0, 0.0, 1.0]);
            h.focus(Role::ColorWell, "Col").press(Key::Enter);
            assert_eq!(h.get(Role::ColorWell, "Col").expanded, Some(true));
            h.ctx().whole_input = whole;
            h.events(vec![InputEvent::Key(Key::Escape), InputEvent::Key(Key::Enter)], Modifiers::NONE);
            h.steps(2);
            assert_eq!(h.get(Role::ColorWell, "Col").expanded, Some(true), "closed, then opened again (in one frame: {whole})");
        }
    }

    #[test]
    fn escape_while_typing_into_the_picker_cancels_the_typing_not_the_picker() {
        // (2026-12-03 review: the picker took Escape before its type-in could, closing it all)
        use crate::access::Role;
        use crate::input::Key;
        let mut h = crate::Harness::new_state(
            |ui, rgba: &mut [f32; 4]| {
                ui.color_edit(rgba, "Col");
                ui.button("After");
            },
            [1.0, 0.0, 0.0, 1.0],
        );
        h.focus(Role::ColorWell, "Col");
        h.press(Key::Enter);
        h.steps(1);
        h.press(Key::Tab).press(Key::Tab).press(Key::Tab);
        assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("Alpha"));
        // Enter types a value in; Escape keeps the old one, and the picker open
        h.press(Key::Enter);
        h.steps(1);
        h.type_text("0.5");
        h.press(Key::Escape);
        h.steps(3);
        assert_eq!(h.get(Role::ColorWell, "Col").expanded, Some(true), "still open");
        assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("Alpha"));
        assert_eq!(h.state()[3], 1.0, "the old value");
        // Escape again, on the slider: the picker closes, focus back on the swatch
        h.press(Key::Escape);
        h.steps(3);
        assert_eq!(h.get(Role::ColorWell, "Col").expanded, Some(false));
        assert_eq!(h.focused().map(|n| (n.role, n.label)), Some((Role::ColorWell, "Col".to_string())));
    }

    /// A picker opened from a swatch in a narrow pane at the window's left is kept in the
    /// window across, not started past its left edge.
    #[test]
    fn a_picker_opened_in_a_narrow_left_pane_is_kept_in_the_window() {
        use crate::access::Role;
        use crate::harness::Harness;
        use crate::widgets::SplitOptions;
        let mut h = Harness::new_state(
            |ui, c: &mut [f32; 4]| {
                ui.split("p", SplitOptions::horizontal("Side", 150.0).height(300.0), |ui| {
                    ui.color_edit(c, "C");
                }, |ui| {
                    ui.label("main");
                });
            },
            [1.0, 0.0, 0.0, 1.0],
        );
        h.ctx().set_separate_popups(true);
        h.set_size(vec2(600.0, 300.0));
        h.steps(2);
        h.click(Role::ColorWell, "C");
        h.steps(2);
        let picker = h.popup(h.get(Role::ColorWell, "C").id.with("popup")).rect;
        assert!(picker.min.x >= 0.0 && picker.max.x <= 600.0, "in the window: {picker:?}");
        h.get(Role::Slider, "Alpha");
    }

    /// A picker open from a swatch scrolled above the window's top is kept in the window
    /// (2026-12-03: it opened above it).
    #[test]
    fn a_picker_open_from_a_swatch_above_the_window_is_kept_in_it() {
        use crate::access::Role;
        use crate::harness::Harness;
        let mut h = Harness::new_state(
            |ui, c: &mut [f32; 4]| {
                ui.scroll_area("page", 300.0, |ui| {
                    ui.add_space(100.0);
                    ui.color_edit(c, "C");
                    ui.allocate(vec2(1.0, 800.0));
                });
            },
            [1.0, 0.0, 0.0, 1.0],
        );
        h.set_size(vec2(400.0, 300.0));
        h.steps(2);
        h.click(Role::ColorWell, "C");
        h.steps(2);
        // (The page wheeled at its left, beside the picker)
        h.scroll_at(vec2(100.0, 250.0), vec2(0.0, -300.0));
        h.steps(3);
        assert!(h.get(Role::ColorWell, "C").rect.max.y < 0.0, "the swatch is above the window");
        assert_eq!(h.get(Role::ColorWell, "C").expanded, Some(true));
        let frame = h.ctx().popup_rects().first().expect("the picker is open").1;
        assert!(frame.min.y >= -0.5 && frame.max.y <= 300.5, "in the window: {frame:?}");
        assert!(!h.get(Role::Slider, "Alpha").offscreen);
    }

    /// In a window too short for the picker, it scrolls, so every part of it can be reached:
    /// the Alpha slider can be scrolled into the window and changed.
    #[test]
    fn a_picker_in_a_short_window_can_be_scrolled_to_its_end() {
        use crate::access::Role;
        use crate::harness::Harness;
        use crate::input::Key;
        for height in [150.0, 120.0] {
            let mut h = Harness::new_state(|ui, c: &mut [f32; 4]| {
                ui.label("top");
                ui.color_edit(c, "Col");
            }, [0.5, 0.5, 0.5, 1.0]);
            h.set_size(vec2(400.0, height));
            h.steps(2);
            h.click(Role::ColorWell, "Col");
            h.steps(3);
            // (Scrolled to its end, when it scrolls)
            if let Some(view) = h.query(Role::ScrollView, "") {
                h.hover_at(view.rect.center());
                h.scroll_at(view.rect.center(), vec2(0.0, -400.0));
                h.steps(2);
            }
            let alpha = h.get(Role::Slider, "Alpha");
            assert!(!alpha.offscreen, "{height}: in view");
            assert!(alpha.rect.min.y >= -0.5 && alpha.rect.max.y <= height + 0.5, "{height}: in the window: {:?}", alpha.rect);
            h.focus(Role::Slider, "Alpha");
            h.press(Key::Left);
            h.steps(2);
            assert!(h.state()[3] < 1.0, "{height}: Alpha changed: {:?}", h.state());
        }
    }
}
