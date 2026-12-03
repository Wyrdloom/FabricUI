//! Dropdowns and tooltips: drawn above everything else.

use crate::access::Role;
use crate::context::{Context, CursorIcon, Id};
use crate::input::{InputEvent, Key};
use crate::geom::{Rect, vec2};
use crate::paint::LayerId;
use crate::ui::{Direction, Response, Sense, Ui};

/// The space between a popup's frame and what's in it.
pub(crate) const POPUP_PAD: f32 = 4.0;

/// What an open dropdown or colour picker drew last frame: the field it opened from
/// (`owner`) and the widgets in it Tab reaches (`items`), where focus may be (for Escape, and
/// for a dialog opening). Kept at the popup's id `.with("focus")`.
#[derive(Default, Clone)]
pub(crate) struct PopupFocus {
    owner: Option<Id>,
    items: Vec<Id>,
}

/// A dialog opening: the open dropdown or colour picker closes when focus is in it (on its
/// field, in it, or nowhere, as for Escape), or under a modal dialog (which leaves it out of
/// reach). Focus in it goes back to its field, so it isn't what the dialog gives focus back to
/// once its widget is gone.
pub(crate) fn close_popup_for_dialog(ctx: &mut Context, modal: bool) {
    let Some(open) = ctx.memory.open_popup else { return };
    let shown = ctx.memory.data.get(&open.with("focus")).and_then(|d| d.downcast_ref::<PopupFocus>()).cloned().unwrap_or_default();
    let focus = ctx.memory.focus;
    let inside = focus.is_some_and(|f| shown.items.contains(&f));
    if modal || inside || focus.is_none() || focus == shown.owner {
        ctx.memory.open_popup = None;
        if inside {
            ctx.give_focus_back(shown.owner);
            ctx.memory.focus_claimed = true;
        }
    }
}

/// Where a popup opened from `field` starts below it and ends above it: 2 points from it, kept
/// in `window` (a field scrolled above the window's top opens it at the top, and one below its
/// bottom at the bottom).
pub(crate) fn popup_anchors(field: Rect, window: Rect) -> (f32, f32) {
    let below = (field.max.y + 2.0).max(window.min.y);
    let above = (field.min.y - 2.0).min(window.max.y);
    (below, above)
}

impl Ui<'_> {
    /// Runs `f` in popup `id` at `rect` (on top of everything, not clipped by this UI), framed
    /// as dropdowns and menus are, as tall as what `f` places. The area is recorded so widgets
    /// under it ignore the pointer next frame.
    pub(crate) fn popup_ui<R>(&mut self, id: Id, rect: Rect, f: impl FnOnce(&mut Ui) -> R) -> (R, Rect) {
        let theme = self.theme().clone();
        let area = self.ctx.painter.begin_area(id, false);
        self.ctx.painter.set_area_scope(area, self.focus_scope);
        let bg = self.ctx.painter.placeholder(LayerId::Popup, Rect::EVERYTHING);
        let pad = POPUP_PAD;
        let inner = Rect::from_min_max(rect.min + vec2(pad, pad), vec2(rect.max.x - pad, rect.min.y + 1e5));
        let requests = self.scroll_request_seq();
        let (r, used) = {
            let mut child = self.child_ui_with_id(inner, Direction::Vertical, id);
            child.layer = LayerId::Popup;
            child.clip = Rect::EVERYTHING;
            // (A popup doesn't scroll with the area it opened from)
            child.scroll_view = None;
            let r = f(&mut child);
            (r, child.used_rect())
        };
        // (Nor does a request made in it that no scroll area in it took: see `Ui::scroll_to_rect`)
        let _ = self.take_scroll_request(requests);
        let frame = Rect::from_min_max(rect.min, vec2(rect.max.x, used.max.y.max(rect.min.y) + pad));
        self.ctx.painter.fill_placeholder(LayerId::Popup, bg, frame, theme.popup_bg, theme.radius);
        self.ctx.painter.rect_stroke(LayerId::Popup, Rect::EVERYTHING, frame, theme.separator, theme.radius, 1.0);
        self.ctx.painter.end_area(area, frame);
        self.ctx.memory.popup_rects.push((id, frame));
        (r, frame)
    }

    /// Runs `f` in popup `id` placed by hand: drawn in the popup layer, unclipped, with nothing
    /// round it, its widgets placed from `rect`'s top left. `f` returns where the popup is (what
    /// it drew over, which widgets under it don't see the pointer through). With `block` false,
    /// the pointer passes through it (a dragged thing under the pointer).
    pub(crate) fn popup_area<R>(&mut self, id: Id, rect: Rect, block: bool, f: impl FnOnce(&mut Ui) -> (R, Rect)) -> R {
        self.popup_area_at(id, rect, block, false, f)
    }

    /// `popup_area`, with `top` over every other popup, an open modal dialog included, its
    /// widgets taking the pointer over it (toasts).
    pub(crate) fn popup_area_at<R>(&mut self, id: Id, rect: Rect, block: bool, top: bool, f: impl FnOnce(&mut Ui) -> (R, Rect)) -> R {
        let area = self.ctx.painter.begin_area(id, false);
        self.ctx.painter.set_area_scope(area, self.focus_scope);
        if top {
            self.ctx.painter.set_area_top(area);
        }
        let requests = self.scroll_request_seq();
        let (r, frame) = {
            let mut child = self.child_ui_with_id(rect, Direction::Vertical, id);
            child.layer = LayerId::Popup;
            child.clip = Rect::EVERYTHING;
            // (A popup doesn't scroll with the area it opened from)
            child.scroll_view = None;
            f(&mut child)
        };
        // (Nor does a request made in it that no scroll area in it took, a modal dialog's
        // included: see `Ui::scroll_to_rect`)
        let _ = self.take_scroll_request(requests);
        self.ctx.painter.end_area(area, frame);
        if block {
            self.ctx.memory.popup_rects.push((id, frame));
        }
        r
    }

    /// A dropdown choosing one of `options`; sets `selected` when one is picked.
    pub fn combo(&mut self, text: &str, selected: &mut usize, options: &[&str]) -> Response {
        let theme = self.theme().clone();
        let field = self.labeled_row(text);
        let id = self.next_id();
        let popup_id: Id = id.with("popup");
        let shown_id = popup_id.with("focus");
        self.popup_escape_first(id, popup_id, true);
        let mut r = self.interact(field, id, Sense::CLICK);
        let open = self.ctx.memory.open_popup == Some(popup_id);
        if r.clicked {
            self.ctx.memory.open_popup = if open { None } else { Some(popup_id) };
        }
        // From the keyboard: Up and Down choose the option before or after, Escape closes. (A
        // disabled one never has focus: `interact` takes it away.)
        if r.has_focus && r.enabled && !options.is_empty() {
            let last = options.len() - 1;
            let mut i = *selected;
            // (Each press in the order made, from a choice past the end as from the last. With
            // Alt, Ctrl or Command, the app's shortcuts)
            let m = self.modifiers();
            let plain = !(m.command || m.ctrl || m.alt);
            while let Some(InputEvent::Key(k)) = self.take_event(|e| plain && matches!(e, InputEvent::Key(Key::Down | Key::Up))) {
                i = if k == Key::Down { i.min(last).saturating_add(1).min(last) } else { i.min(last).saturating_sub(1) };
            }
            if i != *selected {
                *selected = i;
                r.changed = true;
            }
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
        // Escape, while focus is on the field or an option or nothing has it (not elsewhere: the
        // key is for where focus is), closes it, focus going back to the field from an option;
        // before the list is drawn, so the frame closing it draws none (its options, buttons,
        // take no Escape of their own)
        self.popup_escape(id, popup_id, true);
        let is_open = self.ctx.memory.open_popup == Some(popup_id);
        let node = self.access(&r, Role::ComboBox, text);
        node.value = Some(current.to_string());
        node.expanded = Some(is_open);
        if is_open {
            // Placed where it fits in the window: below the field, or above it when there's
            // more room there and it doesn't fit below; taller than the room, it scrolls
            // (2026-12-03, Erik: the Studio's Model list ran past the window's bottom). A field
            // scrolled out of the window at its top or bottom (focus still on it) opens it at
            // that edge
            let (pad, margin) = (POPUP_PAD, 4.0);
            let n = options.len() as f32;
            let content = n * theme.row_height + (n - 1.0).max(0.0) * theme.item_spacing.y;
            let window = self.ctx.window_rect().unwrap_or(Rect::EVERYTHING);
            let (from_below, from_above) = popup_anchors(field, window);
            let below = window.max.y - margin - from_below - pad * 2.0;
            let above = from_above - margin - window.min.y - pad * 2.0;
            let down = content <= below || below >= above;
            let height = content.min(if down { below } else { above }).max(theme.row_height);
            let scrolls = content > height;
            let top = if down { from_below } else { from_above - height - pad * 2.0 };
            let rect = Rect::from_min_size(vec2(field.min.x, top), vec2(field.width(), 0.0));
            let mut picked = None;
            let list = popup_id;
            self.access_node(list, rect, Role::ListBox, text);
            let current_i = *selected;
            // The option chosen is brought into view as the list opens and as the keys move it
            let show_current = r.clicked || r.changed;
            let mut ids = Vec::with_capacity(options.len());
            let stops = self.ctx.memory.focus_order.len();
            let rows = |ui: &mut Ui| {
                for (i, o) in options.iter().enumerate() {
                    let style = if i == current_i { ui.theme().button_on } else { ui.theme().button };
                    let b = ui.button_with(o, &style, Some(f32::INFINITY));
                    let n = ui.access(&b, Role::ListBoxOption, o);
                    n.selected = Some(i == current_i);
                    n.position = Some((i as u32 + 1, options.len() as u32));
                    // (Enter or Space on the option focused pick it when the wheel scrolled it out of
                    // view too: `interact` presses only one in view)
                    let keyed = b.has_focus && !b.clicked && ui.hidden(b.rect) && (ui.consume_plain_key(Key::Enter) || ui.consume_plain_key(Key::Space));
                    if b.clicked || keyed {
                        picked = Some(i);
                    }
                    if show_current && i == current_i {
                        ui.scroll_to_rect(b.rect);
                    }
                    ids.push(b.id);
                }
            };
            // (Its options keep their ids whether it scrolls or not, so focus on one stays as the
            // window's size changes; 2026-12-03: it was lost, and the list scrolled again from
            // where the wheel had left it)
            let (_, frame) = self.with_access_parent(list, |ui| ui.popup_ui(list, rect, |ui| super::dialog::scroll_capped(ui, list.with("scroll"), height, scrolls, r.clicked, rows)));
            // (A screen reader is told where it is, as it's placed with no height)
            self.set_access_rect(list, frame);
            if let Some(i) = picked {
                if i != *selected {
                    *selected = i;
                    r.changed = true;
                }
                self.ctx.memory.open_popup = None;
                // Focus on the option picked (Enter or Space on it) goes back to the field: the
                // option goes with the list, and focus never goes to nothing
                if self.ctx.memory.focus.is_some_and(|f| ids.contains(&f)) {
                    self.ctx.request_focus(id);
                    self.ctx.give_focus_back(Some(id));
                }
                // A screen reader is told the choice made on this frame, not the one drawn
                if let Some(n) = self.access_get(id) {
                    n.value = options.get(i).map(|o| o.to_string());
                    n.expanded = Some(false);
                }
                for (j, oid) in ids.iter().enumerate() {
                    if let Some(n) = self.access_get(*oid) {
                        n.selected = Some(j == i);
                    }
                }
            } else if self.ctx.input.primary.pressed {
                let p = self.ctx.input.pointer.unwrap_or_default();
                if !frame.contains(p) && !field.contains(p) {
                    self.ctx.memory.open_popup = None;
                }
            }
            self.keep_popup_focus(shown_id, id, stops);
        }
        r
    }

    /// `popup_escape`, when Escape comes before Enter or Space this frame: called before field
    /// `id` takes its keys, so Enter opens the popup again as it would a frame later.
    pub(crate) fn popup_escape_first(&mut self, id: Id, popup_id: Id, inside: bool) {
        let key_at = |ui: &Ui, keys: &[Key]| ui.events().iter().position(|e| matches!(e, InputEvent::Key(k) if keys.contains(k)));
        if key_at(self, &[Key::Escape]).is_some_and(|esc| key_at(self, &[Key::Enter, Key::Space]).is_none_or(|press| esc < press)) {
            self.popup_escape(id, popup_id, inside);
        }
    }

    /// Escape, while field `id`'s popup `popup_id` (a dropdown's list, a colour picker) is open
    /// and focus is on the field, in what the popup showed last frame (see `keep_popup_focus`)
    /// or nowhere, closes it, focus going back to the field. Elsewhere, the key is for where
    /// focus is (a dialog round it closes only once the popup is closed).
    ///
    /// With `inside` false, only focus on the field or nowhere counts: a popup whose widgets
    /// may take Escape themselves (a value being typed in, which Escape cancels) checks before
    /// its content with `inside` false, and after it with `inside` true, as a dialog does, so
    /// the key is the focused widget's first.
    pub(crate) fn popup_escape(&mut self, id: Id, popup_id: Id, inside: bool) {
        if self.ctx.memory.open_popup != Some(popup_id) {
            return;
        }
        let focus = self.ctx.memory.focus;
        let shown_id = popup_id.with("focus");
        let ours = focus.is_none_or(|f| f == id || inside && self.ctx.state::<PopupFocus>(shown_id).items.contains(&f));
        if ours && self.consume_key(Key::Escape) {
            self.ctx.memory.open_popup = None;
            if focus.is_some_and(|f| f != id) {
                self.ctx.request_focus(id);
                self.ctx.give_focus_back(Some(id));
            }
        }
    }

    /// Records, at `shown_id`, the popup of field `owner` just drawn: its Tab stops are those
    /// placed since the order held `from`.
    pub(crate) fn keep_popup_focus(&mut self, shown_id: Id, owner: Id, from: usize) {
        let items = self.ctx.memory.focus_order.get(from..).unwrap_or_default().iter().map(|(id, _)| *id).collect();
        *self.ctx.state::<PopupFocus>(shown_id) = PopupFocus { owner: Some(owner), items };
    }

    /// Shows `text` near the pointer once it has rested on `response`'s widget a moment.
    pub fn tooltip(&mut self, response: &Response, text: &str) {
        let mem = &self.ctx.memory;
        let rested = mem.hovered == Some(response.id) && self.ctx.input.time - mem.hovered_since >= self.ctx.theme.tooltip_delay;
        // A screen reader reads it as the widget's description, shown or not
        if let Some(n) = self.ctx.access.get_mut(response.id) {
            n.description = Some(text.to_string());
        }
        if !response.hovered || !rested {
            return;
        }
        let theme = self.theme().clone();
        let Some(p) = self.ctx.input.pointer else { return };
        let g = self.layout_text(text, theme.small_text_size + 1.0, Some(280.0));
        let pad = 6.0;
        let size = g.size + vec2(pad * 2.0, pad * 2.0);
        // Below the pointer and to its right, kept in the window: above it at the window's
        // bottom, and moved left at its right edge
        let mut at = p + vec2(14.0, 18.0);
        if let Some(window) = self.ctx.window_rect() {
            if at.y + size.y > window.max.y {
                at.y = p.y - 4.0 - size.y;
            }
            at.x = at.x.min(window.max.x - size.x).max(window.min.x);
            at.y = at.y.min(window.max.y - size.y).max(window.min.y);
        }
        let r = Rect::from_min_size(at, size);
        // (Drawn in an area of its own, so it can be shown in a surface of its own; it follows
        // the pointer and isn't under it, so it doesn't keep the pointer from anything)
        let area = self.ctx.painter.begin_area(response.id.with("tooltip"), true);
        self.ctx.painter.set_area_scope(area, self.focus_scope);
        self.ctx.painter.rect(LayerId::Tooltip, Rect::EVERYTHING, r, theme.tooltip_bg, theme.radius);
        self.ctx.painter.rect_stroke(LayerId::Tooltip, Rect::EVERYTHING, r, theme.separator, theme.radius, 1.0);
        self.ctx.painter.text(LayerId::Tooltip, Rect::EVERYTHING, r.min + vec2(pad, pad), &g, theme.text);
        self.ctx.painter.end_area(area, r);
    }
}

#[cfg(test)]
mod tests {
    use crate::access::Role;
    use crate::geom::vec2;
    use crate::harness::Harness;
    use crate::input::Key;
    use crate::testing::Driver;
    use crate::ui::Ui;
    use crate::widgets::Dialog;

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
    fn a_screen_reader_hears_the_option_picked_on_the_frame_it_is_picked() {
        use crate::access::{AccessAction, AccessRequest, Role};
        use crate::input::{InputEvent, UiInput};
        let mut h = crate::Harness::new_state(|ui, q: &mut usize| {
            ui.combo("Quality", q, &OPTIONS);
        }, 0usize);
        h.click(Role::ComboBox, "Quality");
        let target = h.get(Role::ListBoxOption, "High").id;
        let tree = h.run(UiInput { events: vec![InputEvent::Access(AccessRequest { target, action: AccessAction::Click })], ..Default::default() }).access.clone();
        assert_eq!(*h.state(), 2);
        let combo = tree.find(Role::ComboBox, "Quality").unwrap();
        assert_eq!((combo.value.as_deref(), combo.expanded), (Some("High"), Some(false)));
        let selected: Vec<_> = tree.all(Role::ListBoxOption).iter().map(|n| n.selected).collect();
        assert_eq!(selected, [Some(false), Some(false), Some(true)]);
    }

    /// Forty options, named "Option 0" to "Option 39".
    fn many() -> Vec<String> {
        (0..40).map(|i| format!("Option {i}")).collect()
    }

    /// The open list's frame (as last drawn) and option `i`'s rect, after a frame with `input`.
    fn open_list(d: &mut Driver, input: crate::input::UiInput, gap: f32, chosen: &mut usize, names: &[&str], i: usize) -> (crate::geom::Rect, crate::geom::Rect) {
        let (_, out) = d.frame(input, |ui| {
            ui.add_space(gap);
            ui.combo("Model", chosen, names)
        });
        let frame = d.ctx.memory.popup_rects_prev.iter().map(|(_, r)| *r).next().expect("the list is open");
        let option = out.access.find(crate::access::Role::ListBoxOption, names[i]).expect("the option is listed").rect;
        (frame, option)
    }

    /// A list longer than the window has room for stays inside the window and scrolls: the
    /// wheel brings later options into view (2026-12-03: the Creator's Model list ran past the
    /// window's bottom, out of reach).
    #[test]
    fn a_long_dropdown_stays_in_the_window_and_scrolls() {
        use crate::input::UiInput;
        let names = many();
        let names: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
        let mut d = Driver::new();
        let mut chosen = 0usize;
        let field = d.idle(|ui| ui.combo("Model", &mut chosen, &names));
        d.click(field.rect.center(), |ui| ui.combo("Model", &mut chosen, &names));
        let (frame, last) = open_list(&mut d, UiInput::default(), 0.0, &mut chosen, &names, 39);
        assert!(frame.min.y >= field.rect.max.y && frame.max.y <= 300.0, "below the field, inside the window: {frame:?}");
        assert!(last.min.y > frame.max.y, "the last option is out of view at first");
        let over = vec2(frame.center().x, frame.center().y);
        for _ in 0..10 {
            open_list(&mut d, UiInput { pointer: Some(over), wheel: vec2(0.0, -400.0), ..Default::default() }, 0.0, &mut chosen, &names, 39);
        }
        let (frame, last) = open_list(&mut d, UiInput::default(), 0.0, &mut chosen, &names, 39);
        assert!(last.min.y >= frame.min.y && last.max.y <= frame.max.y, "scrolled to the last option: {last:?} in {frame:?}");
        let r = d.click(last.center(), |ui| ui.combo("Model", &mut chosen, &names));
        assert!(r.changed());
        assert_eq!(chosen, 39, "and it can be picked");
    }

    /// An option focused in a long list and then scrolled out of view by the wheel is still
    /// picked by Enter or Space (2026-12-03: `interact` presses only a widget in view).
    #[test]
    fn an_option_scrolled_out_of_view_is_picked_by_the_keys() {
        for key in [Key::Enter, Key::Space] {
            let mut h = crate::Harness::new_state(
                |ui, sel: &mut usize| {
                    let names = many();
                    let names: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
                    ui.combo("Model", sel, &names);
                },
                0usize,
            );
            h.set_size(vec2(400.0, 300.0));
            h.steps(2);
            h.focus(Role::ComboBox, "Model");
            h.press(Key::Enter).press(Key::Tab).press(Key::Tab);
            h.steps(2);
            assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("Option 1"));
            let over = h.get(Role::ListBoxOption, "Option 3").rect.center();
            h.hover_at(over);
            h.scroll_at(over, vec2(0.0, -400.0));
            h.steps(2);
            assert!(h.get(Role::ListBoxOption, "Option 1").offscreen, "the wheel scrolled it away");
            h.press(key);
            h.steps(2);
            assert_eq!(*h.state(), 1, "{key:?}: picked");
            assert_eq!(h.get(Role::ComboBox, "Model").expanded, Some(false), "{key:?}: closed");
        }
    }

    /// A list scrolled by the wheel, then not scrolling (the window grew), keeps focus on its
    /// option, and starts scrolling again from its top as the window shrinks back, the option in
    /// view, not from where the wheel left it (2026-12-03: focus was lost as it stopped
    /// scrolling, its options' ids changing, and its scroll area kept its offset while it wasn't
    /// drawn).
    #[test]
    fn a_dropdown_scrolling_again_starts_from_its_top() {
        let mut h = crate::Harness::new_state(
            |ui, sel: &mut usize| {
                let names = many();
                let names: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
                ui.combo("Model", sel, &names);
            },
            0usize,
        );
        h.set_size(vec2(400.0, 300.0));
        h.steps(2);
        h.focus(Role::ComboBox, "Model");
        h.press(Key::Enter).press(Key::Tab).press(Key::Tab);
        h.steps(2);
        assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("Option 1"));
        let over = h.get(Role::ListBoxOption, "Option 3").rect.center();
        h.hover_at(over);
        h.scroll_at(over, vec2(0.0, -400.0));
        h.steps(2);
        assert!(h.get(Role::ListBoxOption, "Option 1").offscreen, "the wheel scrolled it away");
        h.set_size(vec2(400.0, 4000.0));
        h.steps(2);
        assert!(h.query(Role::ScrollView, "").is_none(), "not scrolling");
        assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("Option 1"), "focus kept as it stops scrolling");
        h.set_size(vec2(400.0, 300.0));
        h.step();
        assert!(h.query(Role::ScrollView, "").is_some(), "scrolling again");
        assert!(!h.get(Role::ListBoxOption, "Option 1").offscreen, "in view");
        assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("Option 1"));
    }

    /// Low in the window, a list that doesn't fit below opens above the field; and the option
    /// chosen is in view as it opens.
    #[test]
    fn a_dropdown_low_in_the_window_opens_above_with_the_choice_in_view() {
        use crate::input::UiInput;
        let names = many();
        let names: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
        let mut d = Driver::new();
        let mut chosen = 30usize;
        let field = d.idle(|ui| {
            ui.add_space(240.0);
            ui.combo("Model", &mut chosen, &names)
        });
        d.click(field.rect.center(), |ui| {
            ui.add_space(240.0);
            ui.combo("Model", &mut chosen, &names)
        });
        let (frame, option) = open_list(&mut d, UiInput::default(), 240.0, &mut chosen, &names, 30);
        assert!(frame.max.y <= field.rect.min.y && frame.min.y >= 0.0, "above the field, inside the window: {frame:?}");
        assert!(option.min.y >= frame.min.y && option.max.y <= frame.max.y, "the choice in view: {option:?} in {frame:?}");
        assert_eq!(chosen, 30);
    }

    /// A list open from a field scrolled above the window's top is kept in the window, and
    /// scrolls when it's taller than the window has room for (2026-12-03: it opened above the
    /// window, running past its bottom too).
    #[test]
    fn a_dropdown_open_from_a_field_above_the_window_is_kept_in_it() {
        use crate::access::Role;
        let mut h = crate::Harness::new_state(|ui, chosen: &mut usize| {
            let names = many();
            let names: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
            ui.scroll_area("page", 300.0, |ui| {
                ui.add_space(100.0);
                ui.combo("Model", chosen, &names);
                ui.allocate(vec2(1.0, 800.0));
            });
        }, 0usize);
        h.set_size(vec2(400.0, 300.0));
        h.steps(2);
        h.click(Role::ComboBox, "Model");
        h.steps(2);
        // (The page wheeled at its left, beside the list)
        h.scroll_at(vec2(100.0, 250.0), vec2(0.0, -300.0));
        h.steps(3);
        assert!(h.get(Role::ComboBox, "Model").rect.max.y < 0.0, "the field is above the window");
        assert_eq!(h.get(Role::ComboBox, "Model").expanded, Some(true));
        let frame = h.ctx().popup_rects().first().expect("the list is open").1;
        assert!(frame.min.y >= -0.5 && frame.max.y <= 300.5, "in the window: {frame:?}");
        assert!(!h.get(Role::ListBoxOption, "Option 0").offscreen, "the first option in view");
        assert!(h.get(Role::ListBoxOption, "Option 39").offscreen, "the list scrolls");
    }

    /// And one open from a field scrolled below the window's bottom is kept in it.
    #[test]
    fn a_dropdown_open_from_a_field_below_the_window_is_kept_in_it() {
        use crate::access::Role;
        let mut h = crate::Harness::new_state(|ui, chosen: &mut usize| {
            let names = many();
            let names: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
            ui.scroll_area("page", 300.0, |ui| {
                ui.allocate(vec2(1.0, 400.0));
                ui.combo("Model", chosen, &names);
                ui.allocate(vec2(1.0, 800.0));
            });
        }, 0usize);
        h.set_size(vec2(400.0, 300.0));
        h.steps(2);
        h.scroll_at(vec2(100.0, 250.0), vec2(0.0, -300.0));
        h.steps(2);
        h.click(Role::ComboBox, "Model");
        h.steps(2);
        h.scroll_at(vec2(100.0, 20.0), vec2(0.0, 300.0));
        h.steps(3);
        assert!(h.get(Role::ComboBox, "Model").rect.min.y > 300.0, "the field is below the window");
        assert_eq!(h.get(Role::ComboBox, "Model").expanded, Some(true));
        let frame = h.ctx().popup_rects().first().expect("the list is open").1;
        assert!(frame.min.y >= -0.5 && frame.max.y <= 300.5, "in the window: {frame:?}");
    }

    #[test]
    fn a_dropdown_takes_escape_only_while_focus_is_on_it() {
        use crate::access::Role;
        use crate::input::{Key, Modifiers};
        let mut h = crate::Harness::new_state(|ui, s: &mut (usize, u32)| {
            ui.combo("Quality", &mut s.0, &OPTIONS);
            ui.button("Elsewhere");
            if ui.shortcut(Modifiers::NONE, Key::Escape) {
                s.1 += 1;
            }
        }, (0usize, 0u32));
        let open = |h: &crate::Harness<(usize, u32)>| h.get(Role::ComboBox, "Quality").expanded == Some(true);
        h.click(Role::ComboBox, "Quality");
        assert!(open(&h));
        // Focus elsewhere: Escape is for there
        h.focus(Role::Button, "Elsewhere");
        h.press(Key::Escape);
        assert!(open(&h), "still open");
        assert_eq!(h.state().1, 1, "the app had Escape");
        // On an option: it closes, focus back on the field
        h.focus(Role::ListBoxOption, "High");
        h.press(Key::Escape);
        assert!(!open(&h));
        assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("Quality"));
        assert_eq!(h.state().1, 1);
        // Opened with the pointer, nothing focused
        h.click(Role::ComboBox, "Quality");
        h.press(Key::Escape);
        assert!(!open(&h));
        assert_eq!(h.state().1, 1);
        // On the field
        h.focus(Role::ComboBox, "Quality").press(Key::Enter);
        assert!(open(&h));
        h.press(Key::Escape);
        assert!(!open(&h));
        assert_eq!(h.state().1, 1);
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
    fn popups_come_out_on_their_own_and_take_the_pointer_in_their_own_coordinates() {
        use crate::access::Role;
        use crate::context::CursorIcon;
        use crate::harness::Harness;
        let mut h = Harness::new_state(
            |ui, s: &mut (usize, u32)| {
                ui.combo("Quality", &mut s.0, &OPTIONS);
                let r = ui.button("Document");
                ui.context_menu(&r, |ui| {
                    if ui.menu_item("Copy").clicked() {
                        s.1 += 1;
                    }
                });
            },
            (0, 0),
        );
        h.click(Role::ComboBox, "Quality");
        let joined = h.step().quads.len();
        assert!(h.output().popups.is_empty(), "drawn in the frame");
        h.ctx().set_separate_popups(true);
        let out = h.step().clone();
        // The dropdown's list on its own, where it is, and no longer in the frame
        let list = h.get(Role::ListBox, "Quality");
        assert_eq!(out.popups.iter().map(|p| p.id).collect::<Vec<_>>(), vec![list.id]);
        let popup = h.popup(list.id);
        let high = h.get(Role::ListBoxOption, "High").rect;
        assert!(popup.rect.contains(high.center()));
        assert_eq!(h.ctx().popup_rects(), &[(list.id, popup.rect)]);
        assert!(!popup.quads.is_empty());
        assert_eq!(out.quads.len() + popup.quads.len(), joined);
        // A click on its surface, in its own coordinates, picks the option there
        h.click_popup_at(list.id, high.center() - popup.rect.min);
        assert_eq!(h.state().0, 2);
        assert!(h.output().popups.is_empty(), "picking closes it");
        // A context menu comes out the same way
        h.right_click(Role::Button, "Document");
        let menu = h.get(Role::Menu, "");
        let popup = h.popup(menu.id);
        // (Inside the button, left of and above where the menu opened, at its middle)
        let doc = h.get(Role::Button, "Document").rect.min + vec2(3.0, 3.0);
        // The pointer on the popup's surface never reaches the window under it, even where the
        // surface reaches past the popup over a button
        h.hover_popup_at(menu.id, doc - popup.rect.min);
        assert_eq!(h.output().cursor, CursorIcon::Default);
        let copy = h.get(Role::MenuItem, "Copy").rect.center();
        h.click_popup_at(menu.id, copy - popup.rect.min);
        assert_eq!(h.state().1, 1);
        assert!(h.query(Role::Menu, "").is_none());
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

    /// A clock gone back (a host's clock reset) neither hides a tooltip shown nor holds it
    /// back for as long as it went back.
    #[test]
    fn a_tooltip_stays_shown_when_the_clock_goes_back() {
        let mut d = Driver::new();
        let draw = |ui: &mut crate::Ui| {
            let r = ui.button("Save");
            ui.tooltip(&r, "Saves the project");
            r
        };
        let r = d.idle(draw);
        let (_, without) = d.frame(Default::default(), draw);
        d.hover(r.rect.center(), draw);
        d.time += d.ctx.theme.tooltip_delay;
        let (_, rested) = d.frame(Default::default(), draw);
        assert!(rested.quads.len() > without.quads.len(), "the tooltip is drawn");
        d.time -= 100.0;
        let (_, back) = d.frame(Default::default(), draw);
        assert_eq!(back.quads.len(), rested.quads.len(), "still drawn");
    }

    /// A tooltip by the window's right or bottom edge is kept in the window (above the pointer
    /// at its bottom).
    #[test]
    fn a_tooltip_at_the_window_s_edge_is_kept_in_it() {
        use crate::geom::Rect;
        use crate::harness::Harness;
        use crate::ui::Sense;
        let tip = std::cell::Cell::new(None);
        let mut h = Harness::new(|ui| {
            let id = ui.make_id("corner");
            let r = ui.interact(Rect::from_min_size(vec2(370.0, 280.0), vec2(30.0, 20.0)), id, Sense::CLICK);
            ui.tooltip(&r, "A tooltip long enough to run past the window's right edge from here");
            tip.set(Some(id.with("tooltip")));
        });
        h.ctx().set_separate_popups(true);
        h.set_size(vec2(400.0, 300.0));
        h.hover_at(vec2(385.0, 290.0));
        h.steps(120);
        let r = h.popup(tip.get().unwrap()).rect;
        assert!(r.min.x >= 0.0 && r.min.y >= 0.0 && r.max.x <= 400.0 && r.max.y <= 300.0, "in the window: {r:?}");
    }

    #[test]
    fn a_disabled_dropdown_takes_no_keys_and_one_past_its_options_steps_back_in() {
        use crate::access::Role;
        use crate::harness::Harness;
        use crate::input::Key;
        let mut h = Harness::new_state(
            |ui, s: &mut (bool, usize)| {
                ui.add_enabled(s.0, |ui| ui.combo("Quality", &mut s.1, &OPTIONS));
            },
            (true, 0),
        );
        h.press(Key::Tab);
        h.press(Key::Down);
        assert_eq!(h.state().1, 1);
        h.state_mut().0 = false;
        h.step();
        h.press(Key::Down);
        assert_eq!(h.state().1, 1, "disabled, it doesn't change");
        // A choice past the end steps from the last option, without overflowing
        *h.state_mut() = (true, usize::MAX);
        h.step();
        h.focus(Role::ComboBox, "Quality");
        h.press(Key::Down);
        assert_eq!(h.state().1, 2);
        h.state_mut().1 = usize::MAX;
        h.press(Key::Up);
        assert_eq!(h.state().1, 1);
    }

    #[test]
    fn an_open_dropdown_leaves_the_widgets_after_it_as_they_were() {
        let mut h = crate::harness::Harness::new_state(
            |ui, s: &mut (usize, String)| {
                ui.combo("Quality", &mut s.0, &["Low", "High"]);
                ui.text_edit(&mut s.1, "Name");
            },
            (0, String::new()),
        );
        use crate::access::Role;
        let name = h.get(Role::TextInput, "Name").id;
        h.click(Role::ComboBox, "Quality");
        assert!(h.query(Role::ListBox, "Quality").is_some());
        assert_eq!(h.get(Role::TextInput, "Name").id, name, "its id (its state, and focus on it) kept");
    }

    #[test]
    fn presses_in_one_frame_each_move_a_dropdowns_choice() {
        use crate::access::Role;
        use crate::input::{InputEvent, Key, Modifiers};
        let mut h = crate::harness::Harness::new_state(
            |ui, s: &mut (usize, u32)| {
                ui.combo("Quality", &mut s.0, &OPTIONS);
                if ui.shortcut(Modifiers::NONE, Key::Down) {
                    s.1 += 1;
                }
            },
            (0usize, 0u32),
        );
        h.focus(Role::ComboBox, "Quality");
        // (A frame takes every key it's given, not one: the widget's own order)
        h.ctx().whole_input = true;
        h.events(vec![InputEvent::Key(Key::Down), InputEvent::Key(Key::Down)], Modifiers::NONE);
        assert_eq!(*h.state(), (2, 0), "two down, neither Down the app's");
        h.events(vec![InputEvent::Key(Key::Up), InputEvent::Key(Key::Down), InputEvent::Key(Key::Up), InputEvent::Key(Key::Up)], Modifiers::NONE);
        assert_eq!(h.state().0, 0);
    }

    #[test]
    fn opening_a_dropdown_doesnt_scroll_the_area_round_it() {
        use crate::access::Role;
        // A list that fits, opening below the area's view: nothing in the popup scrolls, and
        // nothing outside it does either
        let mut h = crate::harness::Harness::new_state(
            |ui, s: &mut usize| {
                ui.scroll_area("page", 100.0, |ui| {
                    ui.add_space(60.0);
                    ui.combo("Quality", s, &OPTIONS);
                    ui.allocate(vec2(10.0, 400.0));
                });
            },
            0usize,
        );
        h.set_size(vec2(400.0, 400.0));
        h.step();
        let before = h.get(Role::ComboBox, "Quality").rect;
        h.click(Role::ComboBox, "Quality");
        h.step();
        assert_eq!(h.get(Role::ComboBox, "Quality").expanded, Some(true));
        assert_eq!(h.get(Role::ComboBox, "Quality").rect, before, "the page didn't scroll");
        h.focus(Role::ComboBox, "Quality").press(crate::input::Key::Down);
        h.step();
        assert_eq!(*h.state(), 1);
        assert_eq!(h.get(Role::ComboBox, "Quality").rect, before, "nor as the keys move the choice");
    }

    #[test]
    fn nothing_behind_a_modal_dialog_scrolls_for_what_is_in_it() {
        use crate::access::Role;
        use crate::input::Key;
        // A dropdown opened, and a tree's row moved to, in a modal dialog with no scroll area of
        // its own, drawn in a scroll area
        let mut h = crate::harness::Harness::new_state(
            |ui, s: &mut (usize, bool, usize)| {
                ui.scroll_area("page", 200.0, |ui| {
                    ui.button("Behind");
                    ui.dialog(&mut s.1, "Settings", |ui| {
                        ui.add_space(180.0);
                        ui.combo("Quality", &mut s.0, &OPTIONS);
                        ui.tree("t", "Files", |ui| {
                            for i in 0..3 {
                                if ui.tree_node(i, &format!("Item {i}"), s.2 == i, false, false, |_| {}).clicked() {
                                    s.2 = i;
                                }
                            }
                        });
                    });
                    ui.allocate(vec2(10.0, 800.0));
                });
            },
            (0usize, true, 0usize),
        );
        h.set_size(vec2(400.0, 500.0));
        h.steps(2);
        let before = h.get(Role::Button, "Behind").rect;
        h.click(Role::ComboBox, "Quality");
        h.step();
        assert_eq!(h.get(Role::ComboBox, "Quality").expanded, Some(true));
        assert_eq!(h.get(Role::Button, "Behind").rect, before, "a dropdown opened in the dialog");
        h.press(Key::Escape);
        h.click(Role::TreeItem, "Item 0");
        h.press(Key::End);
        h.step();
        assert_eq!(h.state().2, 2);
        assert_eq!(h.get(Role::Button, "Behind").rect, before, "a tree's row moved to in the dialog");
    }

    #[test]
    fn escape_then_enter_in_one_frame_on_a_combo_in_a_dialog_closes_and_opens_its_list() {
        use crate::access::Role;
        use crate::harness::Harness;
        use crate::input::{InputEvent, Key, Modifiers};
        let app = |ui: &mut crate::ui::Ui, s: &mut (bool, usize)| {
            let mut open = s.0;
            ui.dialog(&mut open, "Dlg", |ui| {
                ui.combo("Pick", &mut s.1, &["A", "B", "C"]);
            });
            s.0 = open;
        };
        // Dialog open, and the list open from the keyboard: what `keys` leave (the dialog open,
        // the list open), in one frame (as the context gives them, or all in it) or apart
        let run = |keys: &[Key], together: bool, whole: bool| {
            let mut h = Harness::new_state(app, (true, 0usize));
            h.steps(2);
            assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("Pick"));
            h.press(Key::Enter);
            assert_eq!(h.get(Role::ComboBox, "Pick").expanded, Some(true));
            if together {
                h.ctx().whole_input = whole;
                h.events(keys.iter().map(|&k| InputEvent::Key(k)).collect(), Modifiers::NONE);
            } else {
                for &k in keys {
                    h.press(k);
                }
            }
            h.steps(3);
            (h.state().0, h.query(Role::ComboBox, "Pick").and_then(|n| n.expanded).unwrap_or(false))
        };
        for keys in [[Key::Escape, Key::Enter], [Key::Enter, Key::Escape], [Key::Escape, Key::Space]] {
            let apart = run(&keys, false, false);
            assert_eq!(run(&keys, true, false), apart, "{keys:?}");
            assert_eq!(run(&keys, true, true), apart, "{keys:?} all in one frame");
        }
        assert_eq!(run(&[Key::Escape, Key::Enter], false, false), (true, true), "closed, then opened again, in the dialog");
    }

    #[test]
    fn an_option_picked_with_the_keyboard_gives_focus_back_to_the_field() {
        // (2026-12-03 review: focus stayed on the option, gone with the list, so it went to
        // nothing: the next Tab started again from the top, and a dialog's Tab left it)
        use crate::access::Role;
        use crate::input::Key;
        let app = |ui: &mut crate::Ui, sel: &mut usize| {
            ui.button("Before");
            ui.combo("Pick", sel, &["A", "B", "C"]);
            ui.button("After");
        };
        for key in [Key::Enter, Key::Space] {
            let mut h = crate::Harness::new_state(app, 0usize);
            h.focus(Role::ComboBox, "Pick");
            h.press(Key::Enter).press(Key::Tab).press(Key::Tab);
            assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("B"));
            h.press(key);
            h.steps(3);
            assert_eq!(*h.state(), 1, "{key:?}");
            assert_eq!(h.get(Role::ComboBox, "Pick").expanded, Some(false));
            assert_eq!(h.focused().map(|n| (n.role, n.label)), Some((Role::ComboBox, "Pick".to_string())), "{key:?}: the field");
            h.press(Key::Tab);
            assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("After"));
        }
        // In a dialog: focus stays in it, on the field
        let mut h = crate::Harness::new_state(
            |ui, (open, sel): &mut (bool, usize)| {
                ui.dialog(open, "Settings", |ui| {
                    ui.combo("Pick", sel, &["A", "B", "C"]);
                    ui.button("OK");
                });
            },
            (true, 0usize),
        );
        h.steps(2);
        h.focus(Role::ComboBox, "Pick");
        h.press(Key::Enter).press(Key::Tab).press(Key::Tab).press(Key::Enter);
        h.steps(3);
        assert_eq!(h.state().1, 1);
        assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("Pick"));
        h.press(Key::Down);
        assert_eq!(h.state().1, 2, "the arrows go on choosing");
    }

    #[derive(Default)]
    struct Page {
        chosen: usize,
        note: bool,
        presses: usize,
    }

    /// A page that scrolls, with a dropdown among its buttons, and a dialog with nothing to
    /// focus in it.
    fn page(ui: &mut Ui, s: &mut Page) {
        ui.scroll_area("page", f32::INFINITY, |ui| {
            for i in 0..30 {
                if i == 12 {
                    ui.combo("Pick", &mut s.chosen, &OPTIONS);
                }
                if ui.button(&format!("b{i}")).clicked() {
                    s.presses += 1;
                }
            }
        });
        Dialog::new("Note").modal(false).closable(false).show(ui, &mut s.note, |ui| {
            ui.label("Saved");
        });
    }

    /// Focus given back to a dropdown's field as its list closes is scrolled into view, so the
    /// keys reach it (2026-12-03: the window shrank while the list was open, and the keys on
    /// the field focus went back to, out of view, did nothing): an option picked, Escape, and a
    /// dialog opening with nothing in it to focus.
    #[test]
    fn focus_given_back_to_a_dropdown_as_its_list_closes_is_scrolled_into_view() {
        type Close = fn(&mut Harness<Page>);
        let ways: [(&str, Close); 3] = [
            ("an option picked", |h| {
                h.press(Key::Enter);
            }),
            ("Escape", |h| {
                h.press(Key::Escape);
            }),
            ("a dialog opening", |h| {
                h.state_mut().note = true;
            }),
        ];
        for (way, close) in ways {
            let mut h = Harness::new_state(page, Page::default());
            h.set_size(vec2(400.0, 600.0));
            h.steps(2);
            h.focus(Role::ComboBox, "Pick");
            h.press(Key::Enter);
            h.steps(2);
            h.press(Key::Tab);
            h.steps(2);
            assert_eq!(h.focused().map(|n| n.role), Some(Role::ListBoxOption), "{way}: on an option");
            h.set_size(vec2(400.0, 200.0));
            h.steps(2);
            close(&mut h);
            h.steps(3);
            assert!(h.query(Role::ListBox, "").is_none(), "{way}: closed");
            assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("Pick"), "{way}");
            assert!(!h.get(Role::ComboBox, "Pick").offscreen, "{way}: in view");
            h.press(Key::Enter);
            h.steps(2);
            assert_eq!(h.get(Role::ComboBox, "Pick").expanded, Some(true), "{way}: Enter opened it again");
        }
    }

    /// Forty options, "o0" to "o39".
    fn forty(ui: &mut Ui, chosen: &mut usize) {
        let names: Vec<String> = (0..40).map(|i| format!("o{i}")).collect();
        let n: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
        ui.combo("Pick", chosen, &n);
    }

    /// A dropdown's list scrolled by the wheel, closed, and opened again shows the choice.
    #[test]
    fn a_dropdown_opened_again_shows_its_choice() {
        let mut h = Harness::new_state(forty, 20usize);
        h.set_size(vec2(400.0, 300.0));
        h.steps(2);
        h.click(Role::ComboBox, "Pick");
        h.steps(3);
        assert!(!h.get(Role::ListBoxOption, "o20").offscreen, "the choice shown");
        let l = h.get(Role::ListBoxOption, "o20").rect;
        h.hover_at(l.center());
        h.scroll_at(l.center(), vec2(0.0, 2000.0));
        h.steps(2);
        assert!(h.get(Role::ListBoxOption, "o20").offscreen, "the wheel scrolled it");
        h.press(Key::Escape);
        h.steps(2);
        h.click(Role::ComboBox, "Pick");
        h.steps(3);
        assert!(!h.get(Role::ListBoxOption, "o20").offscreen, "opened again: the choice shown");
    }

    /// A screen reader is told where a dropdown's list is: round its options, scrolling or not.
    #[test]
    fn a_dropdown_list_tells_a_screen_reader_where_it_is() {
        for height in [600.0, 200.0] {
            let mut h = Harness::new_state(forty, 0usize);
            h.set_size(vec2(400.0, height));
            h.steps(2);
            h.click(Role::ComboBox, "Pick");
            h.steps(3);
            let list = h.get(Role::ListBox, "Pick").rect;
            let first = h.get(Role::ListBoxOption, "o0").rect;
            assert!(list.contains(first.center()), "{height}: the list {list:?} holds its first option {first:?}");
        }
    }
}
