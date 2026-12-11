//! Text, buttons and toggles.

use crate::access::Role;
use crate::context::CursorIcon;
use crate::geom::{Color, Rect, Vec2, vec2};
use crate::paint::{TextureId, kind};
use crate::text::{FontId, Galley, SharedGalley};
use crate::theme::{ButtonStyle, WidgetVisuals};
use crate::ui::{Direction, Response, Sense, Ui};

/// Labels longer than this (in bytes) keep their own layout, and tell screen readers the part
/// in view rather than all of it (as a text field tells them the part round its caret).
const LONG_LABEL: usize = 10_000;
/// A long label notes where every this many characters start, to find the part in view.
const MARK_EVERY: usize = 1024;

#[cfg(test)]
thread_local! {
    /// Bytes of long labels' texts copied, and times one was laid out (asked of the fonts).
    static LONG_COPIED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static LONG_LAID: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A long label's text and its layout, kept while the layout stays what laying it out gives
/// (`SharedGalley::is_current`): a frame drawing it unchanged compares the text, without laying
/// it out, hashing or copying it.
#[derive(Default)]
struct LongLabel {
    text: String,
    laid: Option<SharedGalley>,
    size: u32,
    wrap: Option<u32>,
    /// Where every `MARK_EVERY`th character starts, in bytes.
    marks: Vec<usize>,
}

impl LongLabel {
    /// The layout of `text` at `size`, wrapped at `wrap`: this one's, when it's of them still.
    fn galley(&mut self, fonts: &mut crate::text::Fonts, text: &str, size: f32, wrap: Option<f32>) -> std::sync::Arc<Galley> {
        let current = self.laid.as_ref().is_some_and(|l| l.is_current(fonts));
        if !(current && self.size == size.to_bits() && self.wrap == wrap.map(f32::to_bits) && self.text == text) {
            #[cfg(test)]
            LONG_LAID.with(|n| n.set(n.get() + 1));
            let laid = fonts.layout_shared(text, FontId::DEFAULT, size, wrap);
            if self.text != text {
                #[cfg(test)]
                LONG_COPIED.with(|n| n.set(n.get() + text.len()));
                self.text.clear();
                self.text.push_str(text);
                self.marks = text.char_indices().step_by(MARK_EVERY).map(|(b, _)| b).collect();
            }
            (self.laid, self.size, self.wrap) = (Some(laid), size.to_bits(), wrap.map(f32::to_bits));
        }
        self.laid.as_ref().map(|l| l.galley.clone()).expect("laid out")
    }

    /// Where character `c` of the text starts, in bytes.
    fn byte_of(&self, c: usize) -> usize {
        let Some(&from) = self.marks.get(c / MARK_EVERY) else { return self.text.len() };
        self.text[from..].char_indices().nth(c % MARK_EVERY).map_or(self.text.len(), |(b, _)| from + b)
    }

    /// The part of the text screen readers are told, by bytes: the rows of `galley` (drawn at
    /// `origin`) in `clip`, or the start when none is, at most `LONG_LABEL` bytes.
    fn spoken(&self, galley: &Galley, origin: Vec2, clip: Rect) -> (usize, usize) {
        let (top, bottom) = (clip.min.y - origin.y, clip.max.y - origin.y);
        let a = galley.rows.partition_point(|r| r.y + r.height <= top);
        let b = galley.rows.partition_point(|r| r.y < bottom);
        let from = if a < b { self.byte_of(galley.rows[a].char_start) } else { 0 };
        let to = if a < b { self.byte_of(galley.rows[b - 1].char_start + galley.rows[b - 1].spans.len()) } else { self.text.len() };
        let mut to = to.min(from + LONG_LABEL).max(from);
        while !self.text.is_char_boundary(to) {
            to -= 1;
        }
        (from, to)
    }
}

impl Ui<'_> {
    // --- Text -------------------------------------------------------------------------

    fn text_widget(&mut self, text: &str, size: f32, color: Color, wrap: bool) -> Response {
        self.text_widget_as(text, size, color, wrap, Role::Label)
    }

    fn text_widget_as(&mut self, text: &str, size: f32, color: Color, wrap: bool, role: Role) -> Response {
        let wrap_w = if wrap { Some(self.available_width()) } else { None };
        let id = self.next_id();
        // (Shared with the layout kept, not copied; a long text's layout is kept here too, so an
        // unchanged frame costs what's in view)
        let long = text.len() > LONG_LABEL;
        let mut kept = if long { self.ctx.take_state::<LongLabel>(id) } else { LongLabel::default() };
        let galley = if long { kept.galley(&mut self.ctx.fonts, text, size, wrap_w) } else { self.ctx.fonts.layout_shared(text, FontId::DEFAULT, size, wrap_w).galley };
        // Text that doesn't wrap ends with "…" where it's wider than the room it has (a row's width, or what's left of a
        // row that doesn't wrap), never running past what holds it; its whole text is its tooltip
        let room = match self.layout.dir {
            Direction::Horizontal { wrap: false } => self.available_width(),
            _ => self.layout.max_rect.width(),
        };
        let fitted = (!wrap && !long && room.is_finite() && room > 0.0 && galley.size.x > room + 0.5).then(|| self.layout_text_fitted(text, size, room).0);
        let cut = fitted.is_some();
        // (A fitted box round it is told how much wider it is whole: cut short, or wrapped)
        if let Some(g) = &fitted {
            self.note_narrowed(galley.size.x, g.size.x);
        } else if wrap && !long && galley.rows.len() > 1 && self.measuring_natural() {
            let whole = self.ctx.fonts.layout(text, FontId::DEFAULT, size, None).size.x;
            self.note_narrowed(whole, galley.size.x);
        }
        let galley = match fitted {
            Some(g) => std::sync::Arc::new(g),
            None => galley,
        };
        let rect = self.allocate(galley.size);
        let r = self.interact(rect, id, Sense::HOVER);
        // (Selected with the mouse as a page's text is: its part highlighted under it)
        let selected = self.selectable_text(&r, rect.min, &galley, || galley.clone(), || text.to_string());
        self.paint_galley(rect.min, &galley, color);
        let node = if long {
            let (a, b) = kept.spoken(&galley, rect.min, self.clip);
            *self.ctx.state::<LongLabel>(id) = kept;
            self.access(&r, role, &text[a..b])
        } else {
            self.access(&r, role, text)
        };
        if !long {
            node.text_selection = selected;
        }
        if cut {
            self.tooltip(&r, text);
        }
        r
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
    /// A heading, drawn in the theme's heading font and style, after its mark if it has one.
    pub fn heading(&mut self, text: &str) -> Response {
        let galley = self.layout_heading(text);
        let (mark, mark_colors) = (self.theme().mark, self.theme().mark_colors);
        // The mark is a square as tall as a capital, before the text
        let side = (galley.line_height * 0.8).round();
        let gap = (side * 0.4).round();
        let lead = if mark.is_some() { side + gap } else { 0.0 };
        // A heading wider than the room it has ends with "…", as a label does, never running past what holds it
        // (it was cut off there mid-letter); its whole text is its tooltip, and what a screen reader reads
        let room = match self.layout.dir {
            Direction::Horizontal { wrap: false } => self.available_width(),
            _ => self.layout.max_rect.width(),
        } - lead;
        let size = self.ctx.theme.heading_size;
        let fitted = (room.is_finite() && room > 0.0 && galley.size.x > room + 0.5).then(|| self.layout_titled_fitted(text, size, room));
        let cut = fitted.is_some();
        if let Some((g, _)) = &fitted {
            self.note_narrowed(galley.size.x, g.size.x);
        }
        let (galley, shown) = match fitted {
            Some((g, shown)) => (g, std::borrow::Cow::Owned(shown)),
            None => (galley, std::borrow::Cow::Borrowed(text)),
        };
        let text_shown: &str = &shown;
        let rect = self.allocate(vec2(lead + galley.size.x, galley.size.y));
        if let Some(m) = mark {
            let square = Rect::from_min_size(vec2(rect.min.x, rect.min.y + (galley.line_height - side) * 0.5), vec2(side, side));
            crate::look::paint_mark(&mut self.ctx.painter, self.layer, self.clip, square, m, mark_colors);
        }
        let id = self.next_id();
        let r = self.interact(rect, id, Sense::HOVER);
        let origin = vec2(rect.min.x + lead, rect.min.y);
        // (Copied as written, unless shown in capitals of another length: then as shown)
        let selected = self.selectable_text(&r, origin, &galley, || std::sync::Arc::new(galley.clone()), || {
            let shown = galley.rows.last().map_or(0, |r| r.char_start + r.spans.len());
            if text_shown.chars().count() == shown { text_shown.to_string() } else { text_shown.to_uppercase() }
        });
        let theme = self.ctx.theme.clone();
        crate::look::paint_heading(&mut self.ctx.painter, self.layer, self.clip, origin, &galley, &theme);
        let node = self.access(&r, Role::Heading, text);
        node.level = Some(2);
        // (What's selected is counted in the text shown: none is told of one cut short, as of a long label)
        if !cut {
            node.text_selection = selected;
        }
        if cut {
            self.tooltip(&r, text);
        }
        r
    }

    /// `text` cut to the most of it that fits `room` with "…" after it, laid out at `size` as headings and panel
    /// titles are (in their font, capitals and spacing: `layout_titled`), and the text that shows.
    pub(super) fn layout_titled_fitted(&mut self, text: &str, size: f32, room: f32) -> (Galley, String) {
        let ends: Vec<usize> = text.char_indices().map(|(i, _)| i).skip(1).chain(std::iter::once(text.len())).collect();
        let cut = |n: usize| format!("{}\u{2026}", text[..if n == 0 { 0 } else { ends[n - 1] }].trim_end());
        let (mut lo, mut hi) = (0usize, ends.len());
        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            if self.layout_titled(&cut(mid), size).size.x <= room + 0.5 { lo = mid } else { hi = mid - 1 }
        }
        let shown = cut(lo);
        (self.layout_titled(&shown, size), shown)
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
        let id = self.next_id();
        self.access_node(id, r, Role::Separator, "");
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
        // Sized to its text, it's no wider than the room it has (what's left of a row that doesn't wrap, or a row's
        // width), its text ending with "…" in it, never running past what holds it; at least as wide as "…" itself
        let w = match width {
            Some(w) => w,
            None => {
                let natural = galley.size.x + pad.x * 2.0;
                let room = match self.layout.dir {
                    Direction::Horizontal { wrap: false } => self.available_width(),
                    _ => self.layout.max_rect.width(),
                };
                if room.is_finite() && natural > room + 0.5 {
                    let least = self.layout_text("\u{2026}", size, None).size.x + pad.x * 2.0;
                    let w = room.max(least).min(natural);
                    self.note_narrowed(natural, w);
                    w
                } else {
                    natural
                }
            }
        };
        let rect = self.allocate(vec2(w, h.max(galley.size.y + pad.y * 2.0)));
        let id = self.next_id();
        let r = self.interact(rect, id, Sense::CLICK);
        let v = self.visuals_for(style, &r);
        self.paint_rect(rect, v.bg, radius);
        self.paint_stroke(rect, v.border, radius, 1.0);
        // (Text wider than the button ends with "…", its whole text the button's tooltip)
        let room = rect.width() - pad.x * 2.0;
        let cut = galley.size.x > room + 0.5 && room > 0.0;
        let galley = if cut { self.layout_text_fitted(text, size, room).0 } else { galley };
        let pos = vec2(rect.center().x - galley.size.x * 0.5, rect.center().y - galley.size.y * 0.5);
        self.paint_galley(pos, &galley, v.text);
        if r.hovered && r.enabled {
            self.set_cursor_icon(CursorIcon::PointingHand);
        }
        self.access(&r, Role::Button, text);
        if cut {
            self.tooltip(&r, text);
        }
        r
    }

    pub fn button(&mut self, text: &str) -> Response {
        let style = self.theme().button;
        self.button_with(text, &style, None)
    }

    /// A button with smaller text and padding (in proportion to the theme's, so they scale
    /// with it).
    pub fn small_button(&mut self, text: &str) -> Response {
        let saved = (self.ctx.theme.text_size, self.ctx.theme.button_padding, self.ctx.theme.row_height);
        self.ctx.theme.text_size = self.ctx.theme.small_text_size;
        self.ctx.theme.button_padding = vec2(saved.1.x * 0.625, saved.1.y * 0.5);
        self.ctx.theme.row_height = saved.2 * (5.0 / 6.0);
        let r = self.button(text);
        (self.ctx.theme.text_size, self.ctx.theme.button_padding, self.ctx.theme.row_height) = saved;
        r
    }

    /// A button drawn as switched on or off (tabs, segments, list rows).
    pub fn selectable(&mut self, selected: bool, text: &str) -> Response {
        let style = if selected { self.theme().button_on } else { self.theme().button };
        let r = self.button_with(text, &style, None);
        self.access(&r, Role::ToggleButton, text).selected = Some(selected);
        r
    }

    /// One of `options` as a row of joined buttons; sets `selected` when one is clicked.
    pub fn segmented(&mut self, selected: &mut usize, options: &[&str]) -> Response {
        let mut out: Option<Response> = None;
        let mut ids = Vec::with_capacity(options.len());
        let group = self.next_id();
        let start = Rect::from_min_size(self.cursor(), vec2(0.0, 0.0));
        self.access_node(group, start, Role::RadioGroup, "");
        // As Web UI's switches: joined, outlined in the switched-on colour, the one chosen filled
        // with it
        let on = self.theme().button_on;
        let line = on.idle.bg;
        let text = self.theme().text;
        let off_v = |bg: Color| WidgetVisuals { bg, text, border: Color::TRANSPARENT };
        let off = ButtonStyle { idle: off_v(Color::TRANSPARENT), hovered: off_v(line.alpha(0.25)), active: off_v(line.alpha(0.35)), disabled: WidgetVisuals { text: text.alpha(0.45), ..off_v(Color::TRANSPARENT) } };
        let saved = (self.ctx.theme.item_spacing.x, self.ctx.theme.radius);
        let radius = saved.1;
        self.ctx.theme.item_spacing.x = 0.0;
        self.ctx.theme.radius = 0.0;
        self.with_access_parent(group, |ui| ui.horizontal_wrapped(|ui| {
            for (i, o) in options.iter().enumerate() {
                let style = if *selected == i { on } else { off };
                let mut r = ui.button_with(o, &style, None);
                ui.access(&r, Role::ToggleButton, o).selected = Some(*selected == i);
                if i > 0 {
                    ui.paint_rect(Rect::from_min_size(r.rect.min, vec2(1.0, r.rect.height())), line, 0.0);
                }
                ui.access(&r, Role::RadioButton, o).position = Some((i as u32 + 1, options.len() as u32));
                if r.clicked && *selected != i {
                    *selected = i;
                    r.changed = true;
                }
                ids.push(r.id);
                out = Some(match out {
                    Some(prev) => prev.union(r),
                    None => r,
                });
            }
        }));
        (self.ctx.theme.item_spacing.x, self.ctx.theme.radius) = saved;
        if let Some(o) = &out {
            self.set_access_rect(group, o.rect);
            self.paint_stroke(o.rect, line, radius, 1.0);
        }
        // Each option's state from the choice as it is after this frame's click (one clicked after
        // the old choice was drawn would otherwise still say it's on)
        for (i, id) in ids.into_iter().enumerate() {
            if let Some(n) = self.access_get(id) {
                n.toggled = Some((*selected == i).into());
                n.selected = Some(*selected == i);
            }
        }
        out.unwrap_or_default()
    }

    /// Joined switches as `segmented`'s, each turned on and off by itself (`on[i]` for `options[i]`): Web UI's switch
    /// for flags, such as which kinds of script a list includes. Each is a toggle button to a screen reader, in a group.
    /// Changed when a click turned one on or off.
    pub fn segmented_flags(&mut self, on: &mut [bool], options: &[&str]) -> Response {
        let mut out: Option<Response> = None;
        let mut ids = Vec::with_capacity(options.len());
        let group = self.next_id();
        let start = Rect::from_min_size(self.cursor(), vec2(0.0, 0.0));
        self.access_node(group, start, Role::Group, "");
        let lit = self.theme().button_on;
        let line = lit.idle.bg;
        let text = self.theme().text;
        let off_v = |bg: Color| WidgetVisuals { bg, text, border: Color::TRANSPARENT };
        let off = ButtonStyle { idle: off_v(Color::TRANSPARENT), hovered: off_v(line.alpha(0.25)), active: off_v(line.alpha(0.35)), disabled: WidgetVisuals { text: text.alpha(0.45), ..off_v(Color::TRANSPARENT) } };
        let saved = (self.ctx.theme.item_spacing.x, self.ctx.theme.radius);
        let radius = saved.1;
        self.ctx.theme.item_spacing.x = 0.0;
        self.ctx.theme.radius = 0.0;
        self.with_access_parent(group, |ui| ui.horizontal_wrapped(|ui| {
            for (i, o) in options.iter().enumerate() {
                let is_on = on.get(i).copied().unwrap_or(false);
                let mut r = ui.button_with(o, if is_on { &lit } else { &off }, None);
                ui.access(&r, Role::ToggleButton, o);
                if i > 0 {
                    ui.paint_rect(Rect::from_min_size(r.rect.min, vec2(1.0, r.rect.height())), line, 0.0);
                }
                if r.clicked && let Some(flag) = on.get_mut(i) {
                    *flag = !*flag;
                    r.changed = true;
                }
                ids.push(r.id);
                out = Some(match out {
                    Some(prev) => prev.union(r),
                    None => r,
                });
            }
        }));
        (self.ctx.theme.item_spacing.x, self.ctx.theme.radius) = saved;
        if let Some(o) = &out {
            self.set_access_rect(group, o.rect);
            self.paint_stroke(o.rect, line, radius, 1.0);
        }
        // (Each one's state as it is after this frame's click, as `segmented` does)
        for (i, id) in ids.into_iter().enumerate() {
            let is_on = on.get(i).copied().unwrap_or(false);
            if let Some(n) = self.access_get(id) {
                n.toggled = Some(is_on.into());
            }
        }
        out.unwrap_or_default()
    }

    /// A checkbox's, switch's or radio button's label after its mark (`mark` wide with its gap), wrapped within the
    /// space left: the label, the whole size, and where the label's top is (its first line centred on the mark's row).
    fn mark_label(&mut self, text: &str, mark: f32) -> (crate::text::Galley, Vec2, f32) {
        let theme = self.theme().clone();
        let h = theme.row_height;
        // (In a row that wraps, the whole label goes to the next row rather than breaking beside what's before it)
        let whole = self.layout_text(text, theme.text_size, None).size.x;
        let wrap = (self.room_for(mark + whole) - mark).max(theme.text_size * 4.0);
        let galley = self.layout_text(text, theme.text_size, Some(wrap));
        // (A fitted box round it is told how much wider it is unwrapped)
        self.note_narrowed(whole, galley.size.x);
        let line = self.layout_text("Ag", theme.text_size, None).size.y;
        let top = ((h - line) * 0.5).max(0.0);
        let size = vec2(mark + galley.size.x, h.max(top + galley.size.y));
        (galley, size, top)
    }

    fn check_like(&mut self, value: &mut bool, text: &str, switch: bool) -> Response {
        let theme = self.theme().clone();
        let h = theme.row_height;
        let box_w = if switch { h * 1.5 } else { h * 0.72 };
        let gap = if text.is_empty() { 0.0 } else { theme.item_spacing.x };
        let (galley, size, text_y) = self.mark_label(text, box_w + gap);
        let rect = self.allocate(size);
        let id = self.next_id();
        let mut r = self.interact(rect, id, Sense::CLICK);
        if r.clicked {
            *value = !*value;
            r.changed = true;
        }
        let hover = r.hovered && r.enabled;
        // (Beside the label's first line)
        let cy = rect.min.y + h * 0.5;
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
        self.paint_galley(vec2(rect.min.x + box_w + gap, rect.min.y + text_y), &galley, color);
        if hover {
            self.set_cursor_icon(CursorIcon::PointingHand);
        }
        self.access(&r, if switch { Role::Switch } else { Role::CheckBox }, text).toggled = Some((*value).into());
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
        let d = h * 0.7;
        let (galley, size, text_y) = self.mark_label(text, d + theme.item_spacing.x);
        let rect = self.allocate(size);
        let id = self.next_id();
        let r = self.interact(rect, id, Sense::CLICK);
        let cy = rect.min.y + h * 0.5;
        let c = Rect::from_min_size(vec2(rect.min.x, cy - d * 0.5), vec2(d, d));
        self.paint_rect(c, if r.hovered { theme.field_bg_hovered } else { theme.field_bg }, d * 0.5);
        self.paint_stroke(c, if selected { theme.accent } else { theme.separator }, d * 0.5, 1.0);
        if selected {
            self.paint_rect(c.expand(-d * 0.27), theme.accent, d);
        }
        self.paint_galley(vec2(c.max.x + theme.item_spacing.x, rect.min.y + text_y), &galley, theme.text);
        self.access(&r, Role::RadioButton, text).toggled = Some(selected.into());
        r
    }

    /// A radio button that sets `current` to `value` when clicked.
    pub fn radio_value<T: PartialEq + Clone>(&mut self, current: &mut T, value: T, text: &str) -> Response {
        let mut r = self.radio(*current == value, text);
        if r.clicked && *current != value {
            *current = value;
            r.changed = true;
            // (Drawn as it was before the click: it says it's on from now)
            if let Some(n) = self.access_get(r.id) {
                n.toggled = Some(true.into());
            }
        }
        r
    }

    /// A registered texture (see `UiRenderer::register_texture` and `Context::load_image`) at
    /// `size` points.
    pub fn image(&mut self, texture: TextureId, size: Vec2) -> Response {
        self.image_labeled(texture, size, "")
    }

    /// `image`, named `label` for screen readers (what it shows: a file's name, say).
    pub fn image_labeled(&mut self, texture: TextureId, size: Vec2, label: &str) -> Response {
        let rect = self.allocate(size);
        self.ctx.painter.image(self.layer, self.clip, texture, rect, Rect::from_min_max(vec2(0.0, 0.0), vec2(1.0, 1.0)), Color::WHITE);
        let id = self.next_id();
        let r = self.interact(rect, id, Sense::HOVER);
        self.access(&r, Role::Image, label);
        r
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

    const LONG: &str = "3b8e5d21-7c4f-4a90-b6e2-9d1f0a5c8e47.md in .taskproxy/pages";

    /// A label longer than the space it has wraps under itself (as a web page's does), never reaching past it.
    #[test]
    fn a_checkbox_radio_or_switch_label_wraps_within_its_space() {
        use crate::access::Role;
        let text = "Check for app and plugin updates every 6 hours, and the plugins' too";
        let mut h = crate::Harness::new(move |ui| {
            let (mut a, mut b) = (false, true);
            ui.checkbox(&mut a, text);
            ui.toggle(&mut b, &format!("Switch: {text}"));
            ui.radio(true, &format!("Radio: {text}"));
        });
        h.set_size(vec2(160.0, 600.0)).step();
        for (role, label) in [(Role::CheckBox, text.to_string()), (Role::Switch, format!("Switch: {text}")), (Role::RadioButton, format!("Radio: {text}"))] {
            let r = h.get(role, &label).rect;
            assert!(r.max.x <= 160.0 + 0.5, "{label} reaches {}", r.max.x);
            assert!(r.height() > crate::Theme::default().row_height, "{label} wraps onto more lines");
        }
    }

    /// In a row that wraps, a checkbox whose label doesn't fit what's left of the row goes to the next row whole,
    /// rather than breaking its label beside what's before it (2026-12-09: "Show Full File" after a long file name).
    #[test]
    fn a_checkbox_after_a_long_heading_in_a_wrapping_row_moves_down_whole() {
        use crate::access::Role;
        let mut h = crate::Harness::new(|ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(".taskproxy/pages/e806244f-0b2c-4a5e-9d11-7f3a.md");
                let mut on = false;
                ui.checkbox(&mut on, "Show Full File");
            });
        });
        h.set_size(vec2(420.0, 300.0)).step();
        let (name, check) = (h.get_label(".taskproxy/pages/e806244f-0b2c-4a5e-9d11-7f3a.md").rect, h.get(Role::CheckBox, "Show Full File").rect);
        assert!(check.height() <= crate::Theme::default().row_height + 0.5, "one line: {check:?}");
        assert!(check.min.y >= name.max.y - 0.5, "on the next row: {check:?} {name:?}");
    }

    #[test]
    fn anything_clicked_shows_the_pointing_hand_and_a_text_field_its_caret() {
        use crate::context::CursorIcon;
        let mut h = crate::Harness::new(|ui| {
            let mut on = false;
            ui.checkbox(&mut on, "Queue");
            let mut at = 0;
            ui.tabs(&mut at, &["Commit", "Branches"]);
            let id = ui.make_id("custom");
            let rect = ui.allocate(vec2(80.0, 20.0));
            let r = ui.interact(rect, id, crate::Sense::CLICK);
            ui.access(&r, crate::Role::Button, "Custom");
            let mut text = String::new();
            ui.text_edit(&mut text, "Name");
        });
        h.set_size(vec2(400.0, 300.0)).step();
        for (role, label) in [(crate::Role::CheckBox, "Queue"), (crate::Role::Tab, "Branches"), (crate::Role::Button, "Custom")] {
            h.hover(role, label).step();
            assert_eq!(h.output().cursor, CursorIcon::PointingHand, "{label}");
        }
        h.hover(crate::Role::TextInput, "Name").step();
        assert_eq!(h.output().cursor, CursorIcon::Text);
    }

    #[test]
    fn text_too_wide_for_its_room_ends_with_an_ellipsis_and_text_that_fits_is_left_whole() {
        let mut h = crate::Harness::new(|ui| {
            let (g, cut) = ui.layout_text_fitted("Short", 16.0, 300.0);
            assert!(!cut && g.glyphs.len() == 5);
            let (g, cut) = ui.layout_text_fitted(LONG, 16.0, 120.0);
            assert!(cut && g.size.x <= 120.5, "{}", g.size.x);
            let (none, _) = ui.layout_text_fitted(LONG, 16.0, 0.0);
            assert!(none.size.x <= 20.0, "only the ellipsis: {}", none.size.x);
        });
        h.step();
    }

    #[test]
    fn a_label_or_button_narrower_than_its_text_stays_inside_what_holds_it_with_its_whole_text_spoken() {
        let mut h = crate::Harness::new(|ui| {
            ui.label(LONG);
            ui.button_with(LONG, &ui.theme().button.clone(), Some(100.0));
        });
        h.set_size(vec2(150.0, 200.0)).step();
        let label = h.get(crate::Role::Label, LONG).rect;
        assert!(label.max.x <= 150.5, "{label:?}");
        let button = h.get(crate::Role::Button, LONG);
        assert_eq!(button.description.as_deref(), Some(LONG), "its whole text as its tooltip");
    }

    /// A button sized to a text wider than what holds it, down a page or in a row (what's left of it, or a wrapping
    /// row's width), ends with "…" inside it (it ran on past it); a screen reader reads all of it, and it's the button's
    /// tooltip. One that fits is left whole.
    #[test]
    fn a_button_wider_than_its_room_stays_inside_it_with_its_whole_text_spoken() {
        let mut h = crate::Harness::new(|ui| {
            ui.button(LONG);
            ui.push_id("row", |ui| {
                ui.horizontal(|ui| {
                    ui.button("Go");
                    ui.button(LONG);
                })
            });
            ui.push_id("wrapped", |ui| ui.horizontal_wrapped(|ui| ui.button(LONG)));
            ui.button("Short");
        });
        h.set_size(vec2(150.0, 300.0)).step();
        let buttons = h.all(crate::Role::Button);
        let long: Vec<_> = buttons.iter().filter(|b| b.label == LONG).collect();
        assert_eq!(long.len(), 3);
        for b in long {
            assert!(b.rect.max.x <= 150.5, "{:?}", b.rect);
            assert_eq!(b.description.as_deref(), Some(LONG), "its whole text as its tooltip");
        }
        assert_eq!(h.get(crate::Role::Button, "Short").description, None, "one that fits is left whole");
        let short = h.get(crate::Role::Button, "Short").rect;
        assert!(short.width() < 100.0, "sized to its text: {short:?}");
    }

    /// A heading wider than what holds it ends with "…" inside it, as a label does (it ran on past it, cut off
    /// mid-letter); a screen reader still reads all of it, and it's the heading's tooltip.
    #[test]
    fn a_heading_wider_than_its_room_stays_inside_it_with_its_whole_text_spoken() {
        let mut h = crate::Harness::new(|ui| {
            ui.heading(LONG);
            ui.heading("Short");
        });
        h.set_size(vec2(150.0, 200.0)).step();
        let long = h.get(crate::Role::Heading, LONG);
        assert!(long.rect.max.x <= 150.5, "{:?}", long.rect);
        assert!(long.rect.width() > 60.0, "as much of it as fits: {:?}", long.rect);
        assert_eq!(long.description.as_deref(), Some(LONG), "its whole text as its tooltip");
        assert_eq!(h.get(crate::Role::Heading, "Short").description, None, "one that fits is left whole");
    }

    #[test]
    fn an_image_is_named_for_screen_readers_with_what_it_shows() {
        let mut h = crate::Harness::new(|ui| {
            ui.image_labeled(crate::paint::TextureId(7), vec2(40.0, 20.0), "logo.png");
            ui.image(crate::paint::TextureId(8), vec2(10.0, 10.0));
        });
        h.step();
        assert!(h.query(crate::access::Role::Image, "logo.png").is_some());
        assert!(h.query(crate::access::Role::Image, "").is_some());
    }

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

    /// Each flag turns on and off by itself, leaving the others as they were, and says so to a screen reader.
    #[test]
    fn segmented_flags_turn_on_and_off_one_at_a_time() {
        use crate::access::{Role, Toggled};
        let mut h = crate::Harness::new_state(|ui, on: &mut [bool; 3]| { ui.segmented_flags(on, &["Live", "Saved", "Page"]); }, [true, false, false]);
        h.click(Role::ToggleButton, "Saved").step();
        assert_eq!(*h.state(), [true, true, false]);
        h.click(Role::ToggleButton, "Live").step();
        assert_eq!(*h.state(), [false, true, false]);
        assert_eq!(h.get(Role::ToggleButton, "Live").toggled, Some(Toggled::False));
        assert_eq!(h.get(Role::ToggleButton, "Saved").toggled, Some(Toggled::True));
    }

    #[test]
    fn a_choice_made_says_so_to_a_screen_reader_on_the_frame_it_is_made() {
        use crate::access::{AccessAction, AccessRequest, Role, Toggled};
        use crate::input::{InputEvent, UiInput};
        let mut h = crate::Harness::new_state(
            |ui, s: &mut (usize, u32, bool)| {
                ui.segmented(&mut s.0, &["Size", "Move", "Rotate"]);
                ui.radio_value(&mut s.1, 0, "Small");
                ui.radio_value(&mut s.1, 1, "Large");
                ui.menu_bar(|ui| {
                    ui.menu("View", |ui| {
                        ui.menu_check(&mut s.2, "Wrap");
                    })
                });
            },
            (0, 0, false),
        );
        // The click's own frame: the tree sent then is what a screen reader reads out
        let act = |h: &mut crate::Harness<(usize, u32, bool)>, role: Role, label: &str| {
            let target = h.get(role, label).id;
            h.run(UiInput { events: vec![InputEvent::Access(AccessRequest { target, action: AccessAction::Click })], ..Default::default() }).access.clone()
        };
        let tree = act(&mut h, Role::RadioButton, "Rotate");
        let state = |label: &str| tree.find(Role::RadioButton, label).map(|n| (n.toggled, n.selected));
        assert_eq!(state("Rotate"), Some((Some(Toggled::True), Some(true))), "the option chosen is on");
        assert_eq!(state("Size"), Some((Some(Toggled::False), Some(false))), "the one before is off");
        let tree = act(&mut h, Role::RadioButton, "Large");
        assert_eq!(tree.find(Role::RadioButton, "Large").and_then(|n| n.toggled), Some(Toggled::True));
        h.click(Role::MenuItem, "View");
        let tree = act(&mut h, Role::MenuItemCheckBox, "Wrap");
        assert_eq!(tree.find(Role::MenuItemCheckBox, "Wrap").and_then(|n| n.toggled), Some(Toggled::True));
    }

    #[test]
    fn labels_take_their_texts_room_and_wrap_to_the_width() {
        let mut d = Driver::new();
        let long = "Proportional text from a real font, wrapped to the panel's width";
        let one = d.idle(|ui| ui.label(long));
        let wrapped = d.idle(|ui| ui.vertical_sized(120.0, |ui| ui.wrapped_label(long)));
        assert!(one.rect.width() > 120.0);
        assert!(wrapped.rect.width() <= 121.0 && wrapped.rect.height() > one.rect.height() * 2.0);
    }

    #[test]
    fn an_unchanged_frame_of_a_long_label_costs_what_is_in_view_not_its_length() {
        use crate::access::Role;
        let take = |c: &'static std::thread::LocalKey<std::cell::Cell<usize>>| c.with(|n| n.replace(0));
        let text: Vec<String> = (0..4000).map(|i| format!("Line {i}: the quick brown fox jumps over the lazy dog.")).collect();
        let text = text.join("\n");
        let mut h = crate::Harness::new_state(
            |ui, t: &mut String| {
                ui.scroll_area("doc", 400.0, |ui| ui.label(t));
            },
            text.clone(),
        );
        h.step();
        let spoken = |h: &crate::Harness<String>| h.tree().iter().find(|n| n.role == Role::Label).map(|n| n.label.clone()).unwrap();
        for start in ["Line 0:", "Line 3"] {
            take(&super::LONG_LAID);
            take(&super::LONG_COPIED);
            crate::paint::take_walked();
            let quads = h.step().quads.len();
            assert!(quads > 100, "the rows in view are drawn: {quads}");
            let walked = crate::paint::take_walked();
            assert!(walked < 2_000, "and only those gone through: {walked} of {} glyphs", text.len());
            assert_eq!(take(&super::LONG_LAID), 0, "nothing laid out or looked for again");
            assert_eq!(take(&super::LONG_COPIED), 0, "nor copied");
            // Screen readers are told the part in view
            let said = spoken(&h);
            assert!(said.starts_with(start) && said.len() < super::LONG_LABEL && text.contains(&said), "{:?}", &said[..said.len().min(40)]);
            // ... wherever it's scrolled to
            h.scroll_at(vec2(100.0, 100.0), vec2(0.0, -60_000.0));
        }
        h.scroll_at(vec2(100.0, 100.0), vec2(0.0, -1e7));
        let said = spoken(&h);
        assert!(!said.is_empty() && text.ends_with(&said), "the end is in view: {said:?}");
        // A text changed is laid out and copied once
        h.state_mut().push('!');
        h.step();
        h.step();
        assert_eq!(take(&super::LONG_LAID), 1);
        assert_eq!(take(&super::LONG_COPIED), text.len() + 1);
        assert!(spoken(&h).ends_with('!'));
    }
}
