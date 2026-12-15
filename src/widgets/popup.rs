//! Dropdowns and tooltips: drawn above everything else.

use crate::access::Role;
use crate::context::{Context, CursorIcon, Id};
use crate::input::{InputEvent, Key};
use crate::geom::{Rect, vec2};
use crate::paint::LayerId;
use crate::ui::{Direction, Response, Sense, Ui};
use std::hash::Hash;

/// The space between a popup's frame and what's in it.
pub(crate) const POPUP_PAD: f32 = 4.0;

/// What `Ui::choice_popup` did this frame: a choice picked, or the list closed without one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChoicePopup {
    pub picked: Option<usize>,
    pub closed: bool,
}

/// An open choice list's state: the choice the keys are on, the filter typed, its Tab stops,
/// and whether it's yet to be drawn (so it starts scrolled to the top).
struct ChoiceState {
    /// The frame it was last drawn in: not drawn the frame before, it's opened anew.
    seen: u64,
    opened: bool,
    fresh: bool,
    active: Option<usize>,
    filter: String,
    items: Vec<Id>,
}

impl Default for ChoiceState {
    fn default() -> ChoiceState {
        ChoiceState { seen: 0, opened: false, fresh: true, active: None, filter: String::new(), items: Vec::new() }
    }
}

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
        self.popup_ui_from(id, rect, rect.min, f)
    }

    /// `popup_ui`, opened from `from` (its field's middle, the pointer it opened at): it grows
    /// from there as it opens, and shrinks back there as it closes (`Motion::grow`).
    pub(crate) fn popup_ui_from<R>(&mut self, id: Id, rect: Rect, from: crate::geom::Vec2, f: impl FnOnce(&mut Ui) -> R) -> (R, Rect) {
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
            // (A popup doesn't scroll with the area it opened from, and its text is selected
            // apart from what's under it)
            child.scroll_view = None;
            child.text_region = Some(id);
            let r = f(&mut child);
            (r, child.used_rect())
        };
        // (Nor does a request made in it that no scroll area in it took: see `Ui::scroll_to_rect`)
        let _ = self.take_scroll_request(requests);
        let frame = Rect::from_min_max(rect.min, vec2(rect.max.x, used.max.y.max(rect.min.y) + pad));
        self.ctx.painter.fill_placeholder(LayerId::Popup, bg, frame, theme.popup_bg, theme.radius);
        self.ctx.painter.rect_stroke(LayerId::Popup, Rect::EVERYTHING, frame, theme.separator, theme.radius, 1.0);
        super::motion::ask(self.ctx, area, super::Motion::grow(super::motion::origin_in(frame, from)), 0);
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
            // (A popup doesn't scroll with the area it opened from, and its text is selected
            // apart from what's under it)
            child.scroll_view = None;
            child.text_region = Some(id);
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

    /// Runs `f` over everything drawn here at `rect` (in this UI's window), clipped to it, as a
    /// drawer that floats over a page: widgets under it don't see the pointer, its own popups
    /// open over it, and the page isn't moved. Nothing is drawn round it.
    pub fn floating_area<R>(&mut self, id_source: impl std::hash::Hash, rect: Rect, f: impl FnOnce(&mut Ui) -> R) -> R {
        let id = self.make_id(id_source);
        self.popup_area(id, rect, true, |ui| {
            ui.clip = rect;
            (f(ui), rect)
        })
    }

    /// `floating_area` over `rect` that takes the pointer only over the parts `f` returns, the page under it keeping it
    /// everywhere else: a bubble that floats over a page and may be dragged anywhere in it, taking its presses from
    /// whatever is drawn under it.
    pub fn floating_parts<R>(&mut self, id_source: impl std::hash::Hash, rect: Rect, f: impl FnOnce(&mut Ui) -> (R, Vec<Rect>)) -> R {
        let id = self.make_id(id_source);
        self.popup_area(id, rect, true, |ui| {
            ui.clip = rect;
            let (r, parts) = f(ui);
            ui.ctx.memory.popup_hits.insert(id, parts.into_iter().map(|part| part.intersect(&rect)).collect());
            (r, rect)
        })
    }

    /// One option in a list: the row's width, its text left `lead` points after the padding.
    fn option_row(&mut self, text: &str, style: &crate::theme::ButtonStyle, lead: f32, decorate: &mut dyn FnMut(&mut Ui, Rect) -> f32) -> Response {
        let theme = self.theme();
        let (pad, h, size, radius) = (theme.button_padding, theme.row_height, theme.text_size, theme.radius);
        let galley = self.layout_text(text, size, None);
        let w = self.available_width().max(galley.size.x + pad.x * 2.0 + lead);
        let rect = self.allocate(vec2(w, h.max(galley.size.y + pad.y * 2.0)));
        let id = self.next_id();
        let r = self.interact(rect, id, Sense::CLICK);
        let v = self.visuals_for(style, &r);
        self.paint_rect(rect, v.bg, radius);
        self.paint_stroke(rect, v.border, radius, 1.0);
        // What's drawn at its end first, and the text stopping before it
        let trail = decorate(self, rect).max(0.0);
        let room = rect.width() - trail - 2.0 - pad.x - lead;
        let cut = galley.size.x > room;
        let galley = if cut { self.layout_text_fitted(text, size, room).0 } else { galley };
        let saved = self.clip;
        self.clip = self.clip.intersect(&Rect::from_min_max(rect.min, vec2((rect.max.x - trail - 2.0).max(rect.min.x), rect.max.y)));
        self.paint_galley(vec2(rect.min.x + pad.x + lead, rect.center().y - galley.size.y * 0.5), &galley, v.text);
        self.clip = saved;
        if r.hovered && r.enabled {
            self.set_cursor_icon(crate::context::CursorIcon::PointingHand);
        }
        self.access(&r, Role::Button, text);
        // (Ending with "…" before what's at its end, its whole text is its tooltip)
        if cut {
            self.tooltip(&r, text);
        }
        r
    }

    /// A combo's label and field in a horizontal row: as wide as its label and its widest option
    /// (with its padding and arrow), as Web UI's selects in a row are, never wider than the row; the
    /// field's rect. (In a row, the rest of the row left the widgets after it no room;
    /// 2026-12-04: the Task Manager's filter rules lost their tests and Save Filter.)
    fn fitted_combo_row(&mut self, text: &str, options: &[&str], lead: f32) -> Rect {
        let theme = self.theme().clone();
        let widest = options.iter().map(|o| self.layout_text(o, theme.text_size, None).size.x).fold(0.0f32, f32::max);
        let field_w = widest + lead + theme.button_padding.x * 2.0 + theme.text_size + 8.0;
        let label = (!text.is_empty()).then(|| self.layout_text(text, theme.text_size, None));
        let label_w = label.as_ref().map_or(0.0, |g| g.size.x + theme.item_spacing.x * 2.0);
        // (A wrapping row moves it to the next line when it doesn't fit)
        let (row, label_w) = self.fitted_field_row(label_w, field_w, theme.row_height);
        if let Some(galley) = label {
            self.row_label(text, galley, Rect::from_min_max(row.min, vec2((row.min.x + label_w - 4.0).min(row.max.x), row.max.y)));
        }
        Rect::from_min_max(vec2((row.min.x + label_w).min(row.max.x), row.min.y), row.max)
    }

    /// A dropdown choosing one of `options`; sets `selected` when one is picked.
    pub fn combo(&mut self, text: &str, selected: &mut usize, options: &[&str]) -> Response {
        self.combo_decorated(text, selected, options, 0.0, |_, _, _| 0.0)
    }

    /// `combo`, each option (and the field, for the one chosen) left `lead` points before its
    /// text, and `decorate` called with the option's index and its row to draw more in it (an
    /// icon in the lead, badges at its end), as Web UI's select draws options with pictures. It
    /// returns how wide what it drew at the row's end is, which the text stops before (2026-12-04:
    /// a long name ran under its badges).
    pub fn combo_decorated(&mut self, text: &str, selected: &mut usize, options: &[&str], lead: f32, mut decorate: impl FnMut(&mut Ui, usize, Rect) -> f32) -> Response {
        let theme = self.theme().clone();
        let field = if matches!(self.layout.dir, crate::ui::Direction::Horizontal { .. }) { self.fitted_combo_row(text, options, lead) } else { self.labeled_row(text) };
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
        // A field, as Web UI's selects are: the field colour with a line round it
        let bg = if !r.enabled { theme.field_bg.lerp(theme.panel_bg, 0.5) } else if r.hovered { theme.field_bg_hovered } else { theme.field_bg };
        let v = crate::theme::WidgetVisuals { bg, text: if r.enabled { theme.text } else { theme.weak_text }, border: if r.has_focus { theme.field_border_focused } else { theme.separator } };
        self.paint_rect(field, v.bg, theme.radius);
        self.paint_stroke(field, v.border, theme.radius, 1.0);
        let current = options.get(*selected).copied().unwrap_or("");
        let g = self.layout_text(current, theme.text_size, None);
        let saved = self.clip;
        self.clip = self.clip.intersect(&field.expand(-2.0));
        // (Its end left for the arrow; what's drawn at the row's end first, and the text stopping before it)
        let row = Rect::from_min_max(field.min, vec2(field.max.x - theme.text_size, field.max.y));
        let trail = if *selected < options.len() { decorate(self, *selected, row).max(0.0) } else { 0.0 };
        let room = row.max.x - trail - 2.0 - field.min.x - theme.button_padding.x - lead;
        let value_cut = g.size.x > room;
        let g = if value_cut { self.layout_text_fitted(current, theme.text_size, room).0 } else { g };
        self.clip = self.clip.intersect(&Rect::from_min_max(field.min, vec2((row.max.x - trail - 2.0).max(field.min.x), field.max.y)));
        self.paint_galley(vec2(field.min.x + theme.button_padding.x + lead, field.center().y - g.size.y * 0.5), &g, v.text);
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
        // (The choice ending with "…" in the field, its whole text is the field's tooltip)
        if value_cut {
            self.tooltip(&r, current);
        }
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
                    let b = ui.option_row(o, &style, lead, &mut |ui, rect| decorate(ui, i, rect));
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
            let (_, frame) = self.with_access_parent(list, |ui| ui.popup_ui_from(list, rect, field.center(), |ui| super::dialog::scroll_capped(ui, list.with("scroll"), height, scrolls, r.clicked, rows)));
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

    /// A list of `choices` drawn above everything under `anchor` (the widget it's for) for as
    /// long as the app keeps calling this: the choices of a value loaded after a click on it, or
    /// suggestions that follow what's typed in a field. `current` is marked chosen. A click on a
    /// choice, or Up or Down then Enter or Tab, picks it (`picked`); Escape, or a press outside
    /// it and `anchor`, closes it (`closed`): the app stops calling it either way.
    ///
    /// With `keys`, Up, Down, Enter, Tab and Escape are the list's though focus is elsewhere
    /// (the field typed in, which keeps its caret), and the first choice starts active. More
    /// than eight choices get a box above them that filters them by the words typed in it.
    pub fn choice_popup(&mut self, id_source: impl Hash, anchor: Rect, choices: &[&str], current: Option<usize>, keys: bool) -> ChoicePopup {
        let theme = self.theme().clone();
        let id = self.make_id(("choice_popup", id_source));
        let mut out = ChoicePopup::default();
        let filtering = choices.len() > 8;
        let mut state = std::mem::take(self.ctx.state::<ChoiceState>(id));
        // (The app stopped drawing it without a pick or a close, the field it's for losing focus, say, and
        // draws it again: a list just opened, not the last one's filter and choice the keys were on)
        let frame_no = self.ctx.memory.frame;
        if state.seen + 1 < frame_no {
            state = ChoiceState::default();
        }
        state.seen = frame_no;
        if !state.opened {
            state.opened = true;
            state.active = if keys { Some(0) } else { current };
        }
        let words: Vec<String> = state.filter.to_lowercase().split_whitespace().map(String::from).collect();
        let shown: Vec<usize> = (0..choices.len()).filter(|i| words.iter().all(|w| choices[*i].to_lowercase().contains(w.as_str()))).collect();
        if state.active.is_some_and(|a| !shown.contains(&a)) {
            state.active = shown.first().copied().filter(|_| keys);
        }
        // From the keyboard: in the order pressed
        let m = self.modifiers();
        let plain = !(m.command || m.ctrl || m.alt);
        let in_list = self.ctx.memory.focus.is_some_and(|f| state.items.contains(&f));
        if keys || in_list || self.ctx.memory.focus.is_none() {
            while let Some(InputEvent::Key(k)) = self.take_event(|e| plain && matches!(e, InputEvent::Key(Key::Down | Key::Up | Key::Escape)) || plain && keys && matches!(e, InputEvent::Key(Key::Enter | Key::Tab))) {
                let at = state.active.and_then(|a| shown.iter().position(|s| *s == a));
                match k {
                    Key::Down if !shown.is_empty() => state.active = Some(shown[at.map_or(0, |p| (p + 1) % shown.len())]),
                    Key::Up if !shown.is_empty() => state.active = Some(shown[at.map_or(shown.len() - 1, |p| (p + shown.len() - 1) % shown.len())]),
                    Key::Escape => out.closed = true,
                    Key::Enter | Key::Tab => out.picked = state.active,
                    _ => {}
                }
            }
        }
        if out.closed || out.picked.is_some() {
            *self.ctx.state::<ChoiceState>(id) = ChoiceState::default();
            return out;
        }
        let (pad, margin) = (POPUP_PAD, 4.0);
        let n = shown.len().max(1) as f32 + if filtering { 1.0 } else { 0.0 };
        let content = n * theme.row_height + (n - 1.0).max(0.0) * theme.item_spacing.y;
        let window = self.ctx.window_rect().unwrap_or(Rect::EVERYTHING);
        let (from_below, from_above) = popup_anchors(anchor, window);
        let below = window.max.y - margin - from_below - pad * 2.0;
        let above = from_above - margin - window.min.y - pad * 2.0;
        let down = content <= below || below >= above;
        let height = content.min(if down { below } else { above }).max(theme.row_height);
        let top = if down { from_below } else { from_above - height - pad * 2.0 };
        let width = anchor.width().max(160.0);
        let left = anchor.min.x.min(window.max.x - width - margin).max(window.min.x + margin);
        let rect = Rect::from_min_size(vec2(left, top), vec2(width, 0.0));
        let list = id.with("list");
        self.access_node(list, rect, Role::ListBox, "Choices");
        let stops = self.ctx.memory.focus_order.len();
        let fresh = state.fresh;
        state.fresh = false;
        let mut picked = None;
        let mut ids = Vec::new();
        let mut filter = std::mem::take(&mut state.filter);
        let active = state.active;
        let rows = |ui: &mut Ui| {
            if filtering {
                ui.text_edit(&mut filter, "Filter");
            }
            if shown.is_empty() {
                ui.label("Nothing matches");
            }
            for (pos, &i) in shown.iter().enumerate() {
                let on = Some(i) == current || Some(i) == active;
                let style = if on { ui.theme().button_on } else { ui.theme().button };
                let b = ui.button_with(choices[i], &style, Some(f32::INFINITY));
                let node = ui.access(&b, Role::ListBoxOption, choices[i]);
                node.selected = Some(Some(i) == current);
                node.position = Some((pos as u32 + 1, shown.len() as u32));
                if b.clicked {
                    picked = Some(i);
                }
                if Some(i) == active {
                    ui.scroll_to_rect(b.rect);
                }
                ids.push(b.id);
            }
        };
        let scrolls = content > height;
        let (_, frame) = self.with_access_parent(list, |ui| ui.popup_ui_from(list, rect, anchor.center(), |ui| super::dialog::scroll_capped(ui, list.with("scroll"), height, scrolls, fresh, rows)));
        self.set_access_rect(list, frame);
        state.filter = filter;
        state.items = self.ctx.memory.focus_order.get(stops..).unwrap_or_default().iter().map(|(id, _)| *id).collect();
        if let Some(i) = picked {
            out.picked = Some(i);
        } else if self.ctx.input.primary.pressed {
            let p = self.ctx.input.pointer.unwrap_or_default();
            out.closed = !frame.contains(p) && !anchor.contains(p);
        }
        if out.closed || out.picked.is_some() {
            if self.ctx.memory.focus.is_some_and(|f| ids.contains(&f)) {
                self.ctx.give_focus_back(None);
            }
            state = ChoiceState::default();
        }
        *self.ctx.state::<ChoiceState>(id) = state;
        out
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
        // (Nor over the widget's own open menu, whose first items it would cover)
        if !response.hovered || !rested || super::menu::own_menu_open(self.ctx, response.id) {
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
        // (Growing a little from the pointer, and fading)
        super::motion::ask(self.ctx, area, super::Motion::grow(super::motion::origin_in(r, p)).from_scale(0.96), 0);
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
    fn a_choice_list_picks_by_click_or_keys_and_closes_on_escape_or_a_press_outside() {
        use crate::geom::Rect;
        use crate::input::{InputEvent, UiInput};
        let anchor = Rect::from_min_size(vec2(10.0, 10.0), vec2(120.0, 24.0));
        let mut d = Driver::new();
        let r = d.idle(|ui| ui.choice_popup("status", anchor, &OPTIONS, Some(0), false));
        assert_eq!(r, super::ChoicePopup::default(), "open, nothing picked yet");
        let (_, out) = d.frame(UiInput::default(), |ui| ui.choice_popup("status", anchor, &OPTIONS, Some(0), false));
        let high = out.access.find(Role::ListBoxOption, "High").expect("listed").rect;
        let r = d.click(high.center(), |ui| ui.choice_popup("status", anchor, &OPTIONS, Some(0), false));
        assert_eq!(r.picked, Some(2));
        // Suggestions: keys while the field has focus, the first active
        let keyed = |k: Key| UiInput { events: vec![InputEvent::Key(k)], ..Default::default() };
        d.idle(|ui| ui.choice_popup("mention", anchor, &OPTIONS, None, true));
        d.frame(keyed(Key::Down), |ui| ui.choice_popup("mention", anchor, &OPTIONS, None, true));
        let (r, _) = d.frame(keyed(Key::Enter), |ui| ui.choice_popup("mention", anchor, &OPTIONS, None, true));
        assert_eq!(r.picked, Some(1));
        d.idle(|ui| ui.choice_popup("again", anchor, &OPTIONS, None, true));
        let (r, _) = d.frame(keyed(Key::Escape), |ui| ui.choice_popup("again", anchor, &OPTIONS, None, true));
        assert!(r.closed && r.picked.is_none());
        d.idle(|ui| ui.choice_popup("outside", anchor, &OPTIONS, None, false));
        let mut closed = false;
        d.click(vec2(280.0, 280.0), |ui| closed |= ui.choice_popup("outside", anchor, &OPTIONS, None, false).closed);
        assert!(closed, "a press outside closes it");
    }

    /// A choice list the app stopped drawing with no pick or close (its field lost focus), drawn again
    /// later, is a list just opened: its first choice active, not the one the keys were on before.
    #[test]
    fn a_choice_list_drawn_again_after_a_while_starts_afresh() {
        use crate::geom::Rect;
        use crate::input::{InputEvent, UiInput};
        let anchor = Rect::from_min_size(vec2(10.0, 10.0), vec2(120.0, 24.0));
        let keyed = |k: Key| UiInput { events: vec![InputEvent::Key(k)], ..Default::default() };
        let mut d = Driver::new();
        d.idle(|ui| ui.choice_popup("mention", anchor, &OPTIONS, None, true));
        d.frame(keyed(Key::Down), |ui| ui.choice_popup("mention", anchor, &OPTIONS, None, true));
        d.frame(keyed(Key::Down), |ui| ui.choice_popup("mention", anchor, &OPTIONS, None, true));
        // Not drawn for a few frames, then drawn again
        for _ in 0..3 {
            d.idle(|ui| ui.label("typing elsewhere"));
        }
        d.idle(|ui| ui.choice_popup("mention", anchor, &OPTIONS, None, true));
        let (r, _) = d.frame(keyed(Key::Enter), |ui| ui.choice_popup("mention", anchor, &OPTIONS, None, true));
        assert_eq!(r.picked, Some(0), "the first choice, as when first opened");
    }

    /// In a row, a combo is as wide as its label and widest option, so what follows it in the row
    /// shows beside it; alone, it still takes the whole width. (It took the whole row, leaving the
    /// widgets after it no room.)
    #[test]
    fn a_combo_in_a_row_leaves_room_for_what_follows() {
        let mut h = Harness::new(|ui: &mut Ui| {
            let mut a = 0;
            let mut b = 1;
            ui.horizontal(|ui| {
                ui.combo("Field", &mut a, &OPTIONS);
                ui.combo("", &mut b, &OPTIONS);
                ui.button("Save");
            });
            ui.combo("Alone", &mut a, &OPTIONS);
        });
        h.set_size(vec2(400.0, 300.0)).step();
        let first = h.get(Role::ComboBox, "Field").rect;
        let second = h.all(Role::ComboBox).into_iter().find(|n| n.label.is_empty()).expect("the unlabelled combo").rect;
        let save = h.get(Role::Button, "Save").rect;
        assert!(first.width() > 40.0 && second.width() > 40.0, "{first:?} {second:?}");
        assert!(first.max.x <= second.min.x && second.max.x <= save.min.x && save.max.x <= 400.0, "{first:?} {second:?} {save:?}");
        assert_eq!(first.min.y, save.min.y, "on one row");
        assert!(h.get(Role::ComboBox, "Alone").rect.max.x > 380.0, "alone it takes the width");
    }

    #[test]
    fn a_long_choice_list_filters_by_the_words_typed() {
        use crate::geom::Rect;
        use crate::input::{InputEvent, UiInput};
        let names = many();
        let names: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
        let anchor = Rect::from_min_size(vec2(10.0, 10.0), vec2(120.0, 24.0));
        let mut d = Driver::new();
        let (_, out) = d.frame(UiInput::default(), |ui| ui.choice_popup("many", anchor, &names, None, false));
        let filter = out.access.all(Role::TextInput).first().expect("a filter box").rect;
        d.click(filter.center(), |ui| ui.choice_popup("many", anchor, &names, None, false));
        d.frame(UiInput { events: vec![InputEvent::Text(String::from("n 3"))], ..Default::default() }, |ui| ui.choice_popup("many", anchor, &names, None, false));
        let (_, out) = d.frame(UiInput::default(), |ui| ui.choice_popup("many", anchor, &names, None, false));
        let listed: Vec<String> = out.access.all(Role::ListBoxOption).iter().map(|n| n.label.clone()).collect();
        assert_eq!(listed, ["Option 3", "Option 13", "Option 23", "Option 30", "Option 31", "Option 32", "Option 33", "Option 34", "Option 35", "Option 36", "Option 37", "Option 38", "Option 39"]);
    }

    #[test]
    fn a_dropdown_opens_and_sets_the_option_picked() {
        let mut d = Driver::new();
        let mut quality = 0usize;
        let field = d.idle(|ui| ui.combo("Quality", &mut quality, &OPTIONS));
        d.click(field.rect.center(), |ui| ui.combo("Quality", &mut quality, &OPTIONS));
        assert!(d.ctx.memory.open_popup.is_some());
        // The third option, where it's listed
        let (_, out) = d.frame(Default::default(), |ui| ui.combo("Quality", &mut quality, &OPTIONS));
        let high = out.access.find(Role::ListBoxOption, "High").expect("listed").rect;
        assert!(high.min.y >= field.rect.max.y, "listed below it: {high:?}");
        let r = d.click(high.center(), |ui| ui.combo("Quality", &mut quality, &OPTIONS));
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
        // (Drawn going for a moment, taking nothing)
        assert!(h.ctx().popup_rects().is_empty(), "picking closes it");
        assert!(h.query(Role::ListBox, "Quality").is_none());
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

    /// A combo narrower than its label and choice, down a page or in a row, stays in the room it has, the field kept
    /// in it (in a row, the label took all of it, leaving the field none); the label and choice end with "…", their
    /// whole texts their tooltips, and the field is named with all of its label.
    #[test]
    fn a_combos_label_and_choice_cut_short_stay_in_its_room_with_their_whole_texts_as_tooltips() {
        const LABEL: &str = "Which of the project's servers runs it";
        const CHOICE: &str = "The one on this computer, started by Task Proxy";
        for row in [false, true] {
            let mut h = Harness::new(move |ui| {
                let mut at = 0;
                if row {
                    ui.horizontal(|ui| ui.combo(LABEL, &mut at, &[CHOICE]));
                } else {
                    ui.combo(LABEL, &mut at, &[CHOICE]);
                }
            });
            h.ctx().set_separate_popups(true);
            h.set_size(vec2(260.0, 300.0)).step();
            let field = h.get(Role::ComboBox, LABEL);
            assert!(field.rect.max.x <= 260.5 && field.rect.width() > 60.0, "row {row}: the field in the room: {:?}", field.rect);
            assert_eq!(field.description.as_deref(), Some(CHOICE), "row {row}: the choice cut short as its tooltip");
            assert!(h.output().popups.is_empty());
            // Resting on the label shows its whole text
            h.hover_at(vec2(12.0, field.rect.center().y));
            h.pass_time(2.0).step();
            assert_eq!(h.output().popups.len(), 1, "row {row}: the label's tooltip");
        }
    }

    /// An option of an open combo ending with "…" before what's drawn at its end (badges) has its whole text as its
    /// tooltip; one that fits has none.
    #[test]
    fn an_option_cut_short_before_its_badges_has_its_whole_text_as_its_tooltip() {
        const LONG: &str = "The one on this computer, started by Task Proxy";
        let mut h = Harness::new(|ui| {
            let mut at = 0;
            ui.combo_decorated("Server", &mut at, &["Short", LONG], 0.0, |_, _, _| 150.0);
        });
        h.set_size(vec2(500.0, 400.0)).step();
        h.click(Role::ComboBox, "Server").step();
        assert_eq!(h.get(Role::ListBoxOption, LONG).description.as_deref(), Some(LONG));
        assert_eq!(h.get(Role::ListBoxOption, "Short").description, None);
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

    /// A button's tooltip, shown as the pointer rests on it, goes while its menu is open: it was drawn over the
    /// menu's first items.
    #[test]
    fn a_buttons_tooltip_goes_while_its_menu_is_open() {
        // What's drawn with the pointer resting on it, its menu closed then open, with a tooltip and without
        let drawn = |tip: bool| {
            let mut h = Harness::new(move |ui| {
                let r = ui.button("Logins");
                if tip {
                    ui.tooltip(&r, "Fill one in");
                }
                ui.button_menu(&r, |ui| ui.menu_item("First"));
            });
            h.hover(Role::Button, "Logins").step();
            h.pass_time(5.0).step();
            let closed = h.output().quads.len();
            h.click(Role::Button, "Logins").step();
            h.pass_time(5.0).steps(2);
            h.get(Role::MenuItem, "First");
            (closed, h.output().quads.len())
        };
        let (with, without) = (drawn(true), drawn(false));
        assert!(with.0 > without.0, "shown once rested");
        assert_eq!(with.1, without.1, "not over the menu");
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

    /// A decorated combo draws its extras in the field for the choice and in each option's row,
    /// and picks as a plain one does.
    #[test]
    fn a_decorated_combo_draws_its_extras_in_each_row_and_picks() {
        use crate::access::Role;
        use crate::harness::Harness;
        let app = |ui: &mut crate::ui::Ui, s: &mut (usize, Vec<usize>)| {
            let mut seen = Vec::new();
            ui.combo_decorated("Project", &mut s.0, &["Alpha", "Beta"], 20.0, |_, i, row| {
                assert!(row.width() > 20.0);
                seen.push(i);
                0.0
            });
            s.1 = seen;
        };
        let mut h = Harness::new_state(app, (0usize, Vec::new()));
        h.steps(2);
        assert_eq!(h.state().1, vec![0]);
        h.click(Role::ComboBox, "Project").steps(2);
        assert_eq!(h.state().1, vec![0, 0, 1]);
        h.click(Role::ListBoxOption, "Beta").steps(2);
        assert_eq!(h.state().0, 1);
        assert_eq!(h.state().1, vec![1]);
    }

    /// A drawer floating over a page takes the pointer where it is, the page keeping it elsewhere.
    #[test]
    fn a_floating_area_takes_the_pointer_over_what_is_under_it() {
        use crate::access::Role;
        use crate::geom::{Rect, vec2};
        use crate::harness::Harness;
        let app = |ui: &mut crate::ui::Ui, s: &mut (u32, u32, u32)| {
            if ui.button_with("Under", &ui.theme().button.clone(), Some(400.0)).clicked() {
                s.0 += 1;
            }
            if ui.button("Beside").clicked() {
                s.2 += 1;
            }
            let over = Rect::from_min_size(vec2(200.0, 0.0), vec2(200.0, 300.0));
            ui.floating_area("drawer", over, |ui| {
                if ui.button_with("Over", &ui.theme().button.clone(), Some(200.0)).clicked() {
                    s.1 += 1;
                }
            });
        };
        let mut h = Harness::new_state(app, (0u32, 0u32, 0u32));
        h.steps(2);
        h.click(Role::Button, "Over").steps(2);
        assert_eq!(*h.state(), (0, 1, 0));
        // Under where it floats: the drawer's, not the page's
        let at = h.get(Role::Button, "Over").rect.center();
        h.click_at(at).steps(2);
        assert_eq!(*h.state(), (0, 2, 0));
        // Where it doesn't: the page's
        let under = h.get(Role::Button, "Under").rect;
        h.click_at(vec2(under.min.x + 20.0, under.center().y)).steps(2);
        h.click(Role::Button, "Beside").steps(2);
        assert_eq!(*h.state(), (1, 2, 1));
    }

    /// A floating part takes the pointer from what is drawn under it, even what takes presses, and the page keeps
    /// it everywhere else in the area.
    #[test]
    fn floating_parts_take_the_pointer_only_where_they_are() {
        use crate::access::Role;
        use crate::geom::{Rect, vec2};
        use crate::harness::Harness;
        use crate::ui::Sense;
        let app = |ui: &mut crate::ui::Ui, s: &mut (u32, u32, u32)| {
            let whole = Rect::from_min_size(vec2(0.0, 0.0), vec2(600.0, 400.0));
            // (Under the bubble: something drawn first that takes presses and drags, as a page's list or split may)
            let id = ui.make_id("under");
            if ui.interact(Rect::from_min_size(vec2(300.0, 200.0), vec2(300.0, 200.0)), id, Sense::DRAG).pressed {
                s.0 += 1;
            }
            if ui.button("Beside").clicked() {
                s.2 += 1;
            }
            let bubble = Rect::from_min_size(vec2(500.0, 340.0), vec2(80.0, 40.0));
            ui.floating_parts("bubble", whole, |ui| {
                let id = ui.make_id("bubble");
                let r = ui.interact(bubble, id, Sense::CLICK);
                ui.access(&r, Role::Button, "Bubble");
                if r.clicked() {
                    s.1 += 1;
                }
                ((), vec![bubble])
            });
        };
        let mut h = Harness::new_state(app, (0u32, 0u32, 0u32));
        h.set_size(vec2(600.0, 400.0)).steps(2);
        h.click_at(vec2(540.0, 360.0)).steps(2);
        assert_eq!(*h.state(), (0, 1, 0), "the bubble's");
        let beside = h.get(Role::Button, "Beside").rect.center();
        h.click_at(beside).steps(2);
        assert_eq!(h.state().2, 1, "the page's, elsewhere in the area");
        h.click_at(vec2(320.0, 220.0)).steps(2);
        assert_eq!(h.state().0, 1, "what's under it keeps the pointer beside the bubble");
        // (And it's on a popup only on the bubble, for an app asking: Task Proxy's floating drawers close on a press
        // anywhere else, 2026-12-07)
        assert!(h.ctx().on_popup(vec2(540.0, 360.0)), "on the bubble");
        assert!(!h.ctx().on_popup(vec2(320.0, 220.0)), "beside it");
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
