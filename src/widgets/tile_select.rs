//! A select that opens its options as a grid of square tiles, each with a picture and its name, in a panel by its
//! field, as Web UI's `webui-select` does: the chosen tile marked with a check, a badge in a tile's top right corner,
//! and a filter above the tiles once there are many. The field shows the chosen option's picture and name.

use crate::access::Role;
use crate::context::{CursorIcon, Id};
use crate::geom::{Color, Rect, Vec2, vec2};
use crate::input::{InputEvent, Key};
use crate::text::{FontId, Galley, SpanStyle};
use crate::ui::{Response, Sense, Ui};

/// Options at which the panel shows a field to filter them (Web UI's `FILTER_FROM`).
const FILTER_FROM: usize = 13;
/// The theme colours a monogram is drawn in, picked by its name (Web UI's `MONOGRAM_COLORS`).
const MONOGRAM_COLORS: [&str; 7] = ["primary", "secondary", "tertiary", "info", "success", "title", "active"];

/// What `tile_select`'s `paint` is asked to draw for an option, in the rect it's given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TilePart {
    /// Its picture, in a square: return more than 0 when one was drawn, or 0 for its monogram.
    Picture,
    /// Its badge (counts, status), at the rect's right end: return how wide it is, 0 for none. On a tile it's drawn
    /// last, over the picture where the two meet.
    Badge,
}

/// How a `tile_select` is shown.
#[derive(Clone, Copy, Debug, Default)]
pub struct TileSelect<'a> {
    /// A tile's side, in points: Web UI's `item-size` (7.5 times the text size when None).
    pub item_size: Option<f32>,
    /// The field shows only the chosen option's picture, which carries its name for a screen reader.
    pub icon_only: bool,
    /// Each option's tooltip (its name when None, or for an option past its end).
    pub titles: Option<&'a [&'a str]>,
    /// Shown in the field while nothing is chosen.
    pub placeholder: &'a str,
    /// In a row, the field's width in characters of its text, the name ending with "…" when longer (fitted to what
    /// it shows when None). A field on a line of its own fills the line either way.
    pub width_chars: Option<f32>,
}

/// An open panel's state: the filter typed, and whether it was just opened (focus goes in and the chosen tile is shown).
#[derive(Default)]
struct PanelState {
    filter: String,
    fresh: bool,
    /// The filter field's id, as last drawn.
    filter_id: Option<Id>,
}

/// How many columns of tiles the panel has for `n` options when `fit` fit across the window: enough to keep it wider
/// than tall (at least 3), never more than fit or than there are (Web UI's `place`).
pub(crate) fn columns(n: usize, fit: usize) -> usize {
    let wide = ((n as f32 * 2.0).sqrt().ceil() as usize).max(3);
    n.min(fit).min(wide).max(1)
}

/// The one or two letters a monogram shows: the first letters of a name's first two words, or the first two of its
/// one word, in capitals.
pub(crate) fn initials(name: &str) -> String {
    let words: Vec<&str> = name.split(|c: char| c.is_whitespace() || "_-./".contains(c)).filter(|w| !w.is_empty()).collect();
    let letters: String = match words.as_slice() {
        [] => return String::from("?"),
        [one] => one.chars().take(2).collect(),
        [a, b, ..] => a.chars().take(1).chain(b.chars().take(1)).collect(),
    };
    letters.to_uppercase()
}

fn hash_of(text: &str) -> u32 {
    text.chars().fold(0u32, |h, c| h.wrapping_mul(31).wrapping_add(c as u32))
}

/// A colour mixed over another, `amount` of `top`.
fn mix(bottom: Color, top: Color, amount: f32) -> Color {
    bottom.lerp(top, amount)
}

/// Text that reads on `bg`: black or white.
fn ink_on(bg: Color) -> Color {
    if crate::theme::luminance(bg) > 0.4 { Color::BLACK } else { Color::WHITE }
}

/// Of `text` laid out by `lay`, as much as fits in `lines` lines, with an ellipsis where it was cut.
fn clamped(text: &str, lines: usize, mut lay: impl FnMut(&str) -> Galley) -> Galley {
    let g = lay(text);
    if g.rows.len() <= lines {
        return g;
    }
    let chars: Vec<char> = text.chars().collect();
    let (mut lo, mut hi) = (0usize, chars.len());
    // The most characters that still fit, with the ellipsis
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let cut: String = chars[..mid].iter().collect::<String>().trim_end().to_string() + "…";
        if lay(&cut).rows.len() <= lines { lo = mid } else { hi = mid - 1 }
    }
    lay(&(chars[..lo].iter().collect::<String>().trim_end().to_string() + "…"))
}

impl Ui<'_> {
    /// An option's monogram in `rect`, as Web UI's select draws an option without a picture: a rounded square in a
    /// theme colour its name picks, a sheen over its top, and its initials.
    pub fn monogram(&mut self, name: &str, rect: Rect) {
        let theme = self.theme().clone();
        let hash = hash_of(name);
        let base = theme.named_color(MONOGRAM_COLORS[hash as usize % MONOGRAM_COLORS.len()]).unwrap_or(theme.accent);
        let radius = rect.width() * 0.24;
        self.paint_rect(rect, base, radius);
        let sheen = Rect::from_min_max(rect.min, vec2(rect.max.x, rect.center().y));
        self.paint_rect(sheen, Color::WHITE.alpha(0.12), radius);
        let ink = ink_on(base);
        self.paint_stroke(rect, ink.alpha(0.18), radius, 1.0);
        let letters = initials(name);
        let size = rect.height() * if letters.chars().count() > 1 { 0.38 } else { 0.46 };
        let g = self.ctx.fonts.layout_spans(&[(&letters, bold(size))], None);
        self.paint_galley(rect.center() - g.size * 0.5, &g, ink);
    }

    /// A select of `names` that opens them as a grid of tiles (Web UI's `webui-select`); sets `selected` when one is
    /// picked. `paint` draws an option's picture and badge (see [`TilePart`]), in the field and in its tile; an option
    /// without a picture shows its monogram.
    pub fn tile_select(&mut self, text: &str, selected: &mut usize, names: &[&str], paint: impl FnMut(&mut Ui, usize, TilePart, Rect) -> f32) -> Response {
        self.tile_select_with(text, selected, names, TileSelect::default(), paint)
    }

    /// `tile_select`, shown as `look` says.
    pub fn tile_select_with(&mut self, text: &str, selected: &mut usize, names: &[&str], look: TileSelect, mut paint: impl FnMut(&mut Ui, usize, TilePart, Rect) -> f32) -> Response {
        let theme = self.theme().clone();
        let em = theme.text_size;
        let pad = theme.button_padding.x;
        let pic = (em * 1.4).round();
        let id = self.next_id();
        // As Web UI's field: at least 2em tall, with half its padding above and below what it shows (room for a count
        // over an icon's corner), the picture, name and badges on one line
        let height = theme.row_height.max(em * 2.0);
        let inset = (theme.button_padding.x * 0.5).round();
        let field = if look.icon_only {
            self.allocate(vec2(em * 2.0 + pad * 2.0, theme.row_height.max(em * 2.0 + 4.0)))
        } else {
            let row_height = std::mem::replace(&mut self.ctx.theme.row_height, height);
            let field = if matches!(self.layout.dir, crate::ui::Direction::Horizontal { .. }) { self.fitted_tile_row(text, names.get(*selected).copied().unwrap_or(look.placeholder), pic, look.width_chars) } else { self.labeled_row(text) };
            self.ctx.theme.row_height = row_height;
            field
        };
        let panel_id: Id = id.with("tiles");
        let shown_id = panel_id.with("focus");
        self.popup_escape_first(id, panel_id, true);
        let mut r = self.interact(field, id, Sense::CLICK);
        let was_open = self.ctx.memory.open_popup == Some(panel_id);
        let mut opening = false;
        if r.clicked && !names.is_empty() {
            self.ctx.memory.open_popup = if was_open { None } else { Some(panel_id) };
            opening = !was_open;
        }
        // Down or Up on the field opens it, as Web UI's does
        if r.has_focus && r.enabled && !was_open && !names.is_empty() && (self.consume_plain_key(Key::Down) || self.consume_plain_key(Key::Up)) {
            self.ctx.memory.open_popup = Some(panel_id);
            opening = true;
        }
        if opening {
            *self.ctx.state::<PanelState>(panel_id) = PanelState { filter: String::new(), fresh: true, filter_id: None };
        }

        // The field: the field colour with a line round it, and the chosen option's picture, name and badge
        let bg = if !r.enabled { theme.field_bg.lerp(theme.panel_bg, 0.5) } else if r.hovered { theme.field_bg_hovered } else { theme.field_bg };
        self.paint_rect(field, bg, theme.radius);
        self.paint_stroke(field, if r.has_focus { theme.field_border_focused } else { theme.separator }, theme.radius, 1.0);
        let text_color = if r.enabled { theme.text } else { theme.weak_text };
        let saved = self.clip;
        self.clip = self.clip.intersect(&field.expand(-1.0));
        let current = names.get(*selected).copied();
        let mut name_cut = false;
        match current {
            Some(name) => {
                let side = if look.icon_only { em * 2.0 } else { pic };
                let line = field;
                let picture = Rect::from_min_size(vec2(field.min.x + pad, line.center().y - side / 2.0), vec2(side, side));
                if paint(self, *selected, TilePart::Picture, picture) <= 0.0 {
                    self.monogram(name, picture);
                }
                if !look.icon_only {
                    // (What the field shows sits inside its padding; the badges at its end, beside the name)
                    let row = Rect::from_min_max(vec2(picture.max.x + 6.0, line.min.y + inset), vec2(field.max.x - pad, line.max.y - inset));
                    let badges = row;
                    // (Its badges may stick out of the field, as a count over an icon's corner does: drawn in the clip of
                    // what holds the field, not the field's own)
                    let inside = std::mem::replace(&mut self.clip, saved);
                    let badge = paint(self, *selected, TilePart::Badge, badges).max(0.0);
                    self.clip = inside;
                    // (The name ends with "…" where it meets them)
                    let end = row.max.x - if badge > 0.0 { badge + em } else { 0.0 };
                    let (g, cut) = self.layout_text_fitted(name, em, end - row.min.x);
                    name_cut = cut;
                    let clip = self.clip;
                    self.clip = self.clip.intersect(&Rect::from_min_max(row.min, vec2(end.max(row.min.x), row.max.y)));
                    self.paint_galley(vec2(row.min.x, line.center().y - g.size.y * 0.5), &g, text_color);
                    self.clip = clip;
                }
            }
            None => {
                // (Ending with "…" inside the field, not cut off mid-letter at its edge)
                let (g, cut) = self.layout_text_fitted(look.placeholder, em, field.width() - pad * 2.0);
                name_cut = cut;
                self.paint_galley(vec2(field.min.x + pad, field.center().y - g.size.y * 0.5), &g, theme.weak_text);
            }
        }
        self.clip = saved;
        if r.hovered && r.enabled {
            self.set_cursor_icon(CursorIcon::PointingHand);
        }
        self.popup_escape(id, panel_id, true);
        let is_open = self.ctx.memory.open_popup == Some(panel_id);
        let label = if text.is_empty() && look.icon_only { current.unwrap_or("") } else { text };
        let node = self.access(&r, Role::ComboBox, label);
        node.value = current.map(String::from);
        node.expanded = Some(is_open);
        let title_of = |i: usize| look.titles.and_then(|t| t.get(i).copied()).unwrap_or(names[i]);
        // (Its tooltip is the option's title when that isn't its name, or its whole name when ending with "…")
        if let Some(name) = current {
            let title = title_of(*selected).to_string();
            if title != name || look.icon_only || name_cut {
                self.tooltip(&r, &title);
            }
        } else if name_cut {
            self.tooltip(&r, look.placeholder);
        }
        if !is_open {
            return r;
        }

        // The panel: tiles in columns that keep it wider than tall, below the field or above it when there's more room
        // there, scrolling only when they don't fit in the window
        let size = look.item_size.unwrap_or(em * 7.5).round();
        let gap = (em * 0.6).round();
        let margin = 8.0;
        let window = self.ctx.window_rect().unwrap_or(Rect::from_min_size(Vec2::ZERO, vec2(1e4, 1e4)));
        let mut state = std::mem::take(self.ctx.state::<PanelState>(panel_id));
        let filtering = names.len() >= FILTER_FROM;
        let words = state.filter.trim().to_lowercase();
        let shown: Vec<usize> = (0..names.len()).filter(|&i| words.is_empty() || names[i].to_lowercase().contains(&words)).collect();
        let fit = (((window.width() - margin * 2.0 - gap * 2.0 + gap) / (size + gap)).floor() as usize).max(1);
        let cols = columns(names.len(), fit);
        let rows = shown.len().div_ceil(cols).max(1);
        let width = cols as f32 * size + (cols - 1) as f32 * gap + gap * 2.0;
        let filter_h = if filtering { theme.row_height + gap } else { 0.0 };
        let grid_h = rows as f32 * size + (rows - 1) as f32 * gap;
        let content = filter_h + grid_h + gap * 2.0;
        let (from_below, from_above) = super::popup::popup_anchors(field, window);
        let below = window.max.y - margin - from_below;
        let above = from_above - margin - window.min.y;
        let down = content <= below || below >= above;
        let height = content.min(if down { below } else { above }).max(size.min(content));
        let top = if down { from_below + 2.0 } else { from_above - height - 2.0 };
        let left = field.min.x.min(window.max.x - width - margin).max(window.min.x + margin);
        let panel = Rect::from_min_size(vec2(left, top), vec2(width, height));
        let grid_view = (height - filter_h - gap * 2.0).max(0.0);
        let scrolls = grid_h > grid_view + 0.5;

        let fresh = std::mem::replace(&mut state.fresh, false);
        let stops = self.ctx.memory.focus_order.len();
        let tile_ids: Vec<Id> = (0..names.len()).map(|i| panel_id.with(("tile", i))).collect();
        let focused_tile = self.ctx.memory.focus.and_then(|f| tile_ids.iter().position(|t| *t == f));
        // Arrow keys move through the grid by row and column, Home and End go to the ends
        let mut move_to: Option<usize> = None;
        if let Some(at) = focused_tile.and_then(|f| shown.iter().position(|s| *s == f)) {
            let m = self.modifiers();
            if !(m.command || m.ctrl || m.alt) {
                while let Some(InputEvent::Key(k)) = self.take_event(|e| matches!(e, InputEvent::Key(Key::Left | Key::Right | Key::Up | Key::Down | Key::Home | Key::End))) {
                    let from = move_to.unwrap_or(at) as isize;
                    let next = match k {
                        Key::Left => from - 1,
                        Key::Right => from + 1,
                        Key::Up => from - cols as isize,
                        Key::Down => from + cols as isize,
                        Key::Home => 0,
                        _ => shown.len() as isize - 1,
                    };
                    if next >= 0 && (next as usize) < shown.len() {
                        move_to = Some(next as usize);
                    }
                }
            }
        }
        // Down or Enter in the filter goes to the first tile shown (before the field takes them as its own)
        if state.filter_id.is_some() && self.ctx.memory.focus == state.filter_id && !shown.is_empty() && (self.consume_plain_key(Key::Down) || self.consume_plain_key(Key::Enter)) {
            move_to = Some(0);
        }
        let start = shown.iter().position(|s| *s == *selected).unwrap_or(0);
        let mut picked: Option<usize> = None;
        let mut filter = std::mem::take(&mut state.filter);
        let mut filter_id = None;
        let current_i = *selected;
        let list = panel_id;
        self.access_node(list, panel, Role::ListBox, if text.is_empty() { "Choose" } else { text });
        let frame = self.with_access_parent(list, |ui| {
            ui.popup_area(panel_id, panel, true, |ui| {
                let t = ui.theme().clone();
                let surface = mix(t.panel_bg, t.text, 0.06);
                let border = t.text.alpha(0.14);
                let corner = t.radius * 2.0;
                ui.paint_rect(panel, t.panel_bg, corner);
                ui.paint_stroke(panel, border, corner, 1.0);
                ui.clip = panel;
                let inner = panel.expand(-gap);
                let mut child = ui.child_ui_with_id(inner, crate::ui::Direction::Vertical, panel_id.with("inner"));
                if filtering {
                    let f = child.text_edit(&mut filter, "Filter");
                    if let Some(n) = child.access_get(f.id) {
                        n.label = String::from("Filter the options");
                    }
                    if fresh {
                        child.ctx.request_focus(f.id);
                    }
                    filter_id = Some(f.id);
                    child.allocate(vec2(0.0, gap - child.theme().item_spacing.y).max(Vec2::ZERO));
                }
                let draw = |ui: &mut Ui| {
                    let origin = ui.cursor();
                    ui.allocate(vec2(inner.width(), grid_h));
                    for (pos, &i) in shown.iter().enumerate() {
                        let (row, col) = (pos / cols, pos % cols);
                        let rect = Rect::from_min_size(origin + vec2(col as f32 * (size + gap), row as f32 * (size + gap)), vec2(size, size));
                        let tid = tile_ids[i];
                        let b = ui.interact(rect, tid, Sense::CLICK);
                        let on = i == current_i;
                        let lift = if b.hovered { -2.0 } else { 0.0 };
                        let tile = rect.translate(vec2(0.0, lift));
                        let accent = t.named_color("active").unwrap_or(t.accent);
                        let fill = if on { mix(surface, accent, 0.12) } else if b.hovered { mix(surface, t.named_color("title").unwrap_or(t.accent), 0.08) } else { surface };
                        let edge = if on { accent } else if b.hovered { t.named_color("title").unwrap_or(t.accent).alpha(0.7) } else { border };
                        ui.paint_rect(tile, fill, corner);
                        ui.paint_stroke(tile, edge, corner, if on { 2.0 } else { 1.0 });
                        if b.has_focus {
                            ui.paint_stroke(tile.expand(3.0), t.focus_ring, corner + 3.0, 2.0);
                        }
                        // Its picture and name, the same whether it has a badge or not
                        let saved = ui.clip;
                        ui.clip = ui.clip.intersect(&tile);
                        let name = clamped(names[i], 2, |s| ui.ctx.fonts.layout_spans(&[(s, bold(em * 0.85))], Some(size - em * 1.2)));
                        let line = name.line_height.max(1.0);
                        let name_h = line * 2.0;
                        let side = (size * 0.48).min(em * 4.5);
                        let gap_in = em * 0.55;
                        let total = side + gap_in + name_h;
                        let top = tile.center().y - total / 2.0 + em * 0.075;
                        let picture = Rect::from_min_size(vec2(tile.center().x - side / 2.0, top), vec2(side, side));
                        if paint(ui, i, TilePart::Picture, picture) <= 0.0 {
                            ui.monogram(names[i], picture);
                        }
                        let name_top = picture.max.y + gap_in;
                        ui.paint_galley(vec2(tile.center().x - name.size.x / 2.0, name_top), &name, t.text);
                        if on {
                            let d = em * 1.35;
                            let check = Rect::from_min_size(tile.min + vec2(em * 0.45, em * 0.45), vec2(d, d));
                            ui.paint_rect(check, accent, d / 2.0);
                            paint_check(ui, check, ink_on(accent));
                        }
                        // Then its badge in the top right corner (clear of the chosen check), 2.4em tall: over the
                        // picture where the two meet
                        let inset = em * 0.3;
                        let corner_row = Rect::from_min_max(vec2(tile.min.x + if on { em * 2.2 } else { inset }, tile.min.y + inset), vec2(tile.max.x - inset, tile.min.y + inset + em * 2.4));
                        paint(ui, i, TilePart::Badge, corner_row);
                        ui.clip = saved;
                        if b.hovered {
                            ui.set_cursor_icon(CursorIcon::PointingHand);
                        }
                        let n = ui.access(&b, Role::ListBoxOption, names[i]);
                        n.selected = Some(on);
                        n.position = Some((pos as u32 + 1, shown.len() as u32));
                        let title = title_of(i);
                        if title != names[i] || name.rows.len() > 1 && name.glyphs.len() < names[i].chars().count() {
                            ui.tooltip(&b, title);
                        }
                        let keyed = b.has_focus && (ui.consume_plain_key(Key::Enter) || ui.consume_plain_key(Key::Space));
                        if b.clicked || keyed {
                            picked = Some(i);
                        }
                        let want = move_to.map(|m| shown[m]).or(if fresh && !filtering { shown.get(start).copied() } else { None });
                        if want == Some(i) {
                            ui.ctx.request_focus(tid);
                            ui.scroll_to_rect(rect);
                        } else if fresh && i == current_i {
                            ui.scroll_to_rect(rect);
                        }
                    }
                };
                super::dialog::scroll_capped(&mut child, panel_id.with("scroll"), grid_view, scrolls, fresh, draw);
                drop(child);
                // (Growing from its field as it opens, and back into it as it closes)
                ui.area_motion(super::Motion::grow(super::motion::origin_in(panel, field.center())));
                ((), panel)
            });
            panel
        });
        self.set_access_rect(list, frame);
        state.filter = filter;
        state.filter_id = filter_id;
        *self.ctx.state::<PanelState>(panel_id) = state;
        self.keep_popup_focus(shown_id, id, stops);
        if let Some(i) = picked {
            if i != *selected {
                *selected = i;
                r.changed = true;
            }
            self.ctx.memory.open_popup = None;
            // Focus goes back to the field, as the tiles go with the panel
            self.ctx.request_focus(id);
            self.ctx.give_focus_back(Some(id));
            if let Some(n) = self.access_get(id) {
                n.value = names.get(i).map(|s| s.to_string());
                n.expanded = Some(false);
            }
        } else if self.ctx.input.primary.pressed && !opening {
            let p = self.ctx.input.pointer.unwrap_or_default();
            if !frame.contains(p) && !field.contains(p) {
                self.ctx.memory.open_popup = None;
            }
        }
        r
    }

    /// A tile select's label and field in a horizontal row: as wide as its label and the option it shows with its
    /// picture (the field holds only the one chosen, as Web UI's does), never wider than the row; the field's rect.
    fn fitted_tile_row(&mut self, text: &str, shown: &str, pic: f32, chars: Option<f32>) -> Rect {
        let theme = self.theme().clone();
        let shown_w = match chars {
            Some(chars) => self.layout_text("0", theme.text_size, None).size.x * chars,
            None => self.layout_text(shown, theme.text_size, None).size.x,
        };
        let field_w = shown_w + pic + 6.0 + theme.button_padding.x * 2.0 + 2.0;
        let label = (!text.is_empty()).then(|| self.layout_text(text, theme.text_size, None));
        let label_w = label.as_ref().map_or(0.0, |g| g.size.x + theme.item_spacing.x * 2.0);
        let (row, label_w) = self.fitted_field_row(label_w, field_w, theme.row_height);
        // (A label longer than its part of the row ends with "…", where it ran on under the field)
        if let Some(galley) = label {
            self.row_label(text, galley, Rect::from_min_max(row.min, vec2((row.min.x + label_w - 4.0).min(row.max.x), row.max.y)));
        }
        Rect::from_min_max(vec2((row.min.x + label_w).min(row.max.x), row.min.y), row.max)
    }
}

fn bold(size: f32) -> SpanStyle {
    SpanStyle { weight: 700, ..SpanStyle::new(FontId::DEFAULT, size) }
}

/// A check mark in `r`, as Web UI's (`M6.5 12.5l3.5 3.5 7.5-8` in a 24 box), in strokes `color`.
pub(crate) fn paint_check(ui: &mut Ui, r: Rect, color: Color) {
    let at = |x: f32, y: f32| r.min + vec2(x / 24.0 * r.width(), y / 24.0 * r.height());
    let w = r.width() * 2.6 / 24.0 / 2.0;
    for (a, b) in [(at(6.5, 12.5), at(10.0, 16.0)), (at(10.0, 16.0), at(17.5, 8.0))] {
        let d = b - a;
        let len = (d.x * d.x + d.y * d.y).sqrt().max(1e-3);
        let n = vec2(-d.y / len * w, d.x / len * w);
        ui.paint_corners([a + n, b + n, b - n, a - n], color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::Harness;
    use std::cell::RefCell;
    use std::rc::Rc;

    const FEW: [&str; 4] = ["Storefront", "Docs", "Task Proxy App", "Api"];

    fn many() -> Vec<String> {
        (0..20).map(|i| format!("Project {i:02}")).collect()
    }

    #[test]
    fn columns_keep_the_panel_wider_than_tall_and_within_the_window() {
        assert_eq!(columns(1, 10), 1);
        assert_eq!(columns(4, 10), 3);
        assert_eq!(columns(20, 10), 7);
        assert_eq!(columns(45, 10), 10);
        assert_eq!(columns(45, 4), 4, "never more than fit");
    }

    #[test]
    fn initials_are_the_first_letters_of_two_words_or_of_one() {
        assert_eq!(initials("Task Proxy App"), "TP");
        assert_eq!(initials("cosmos"), "CO");
        assert_eq!(initials("fabric-ui"), "FU");
        assert_eq!(initials("  "), "?");
    }

    #[test]
    fn the_field_shows_the_choice_and_opens_a_grid_of_tiles_where_a_click_picks_one() {
        let chosen = Rc::new(RefCell::new(0usize));
        let seen = chosen.clone();
        let mut h = Harness::new(move |ui| {
            ui.tile_select("Project", &mut seen.borrow_mut(), &FEW, |_, _, _, _| 0.0);
        });
        h.set_size(vec2(900.0, 700.0)).step();
        let field = h.get(Role::ComboBox, "Project");
        assert_eq!(field.value.as_deref(), Some("Storefront"));
        assert!(h.query(Role::ListBoxOption, "Docs").is_none(), "closed");
        h.click(Role::ComboBox, "Project").step();
        let tiles = h.all(Role::ListBoxOption);
        assert_eq!(tiles.len(), 4);
        assert_eq!(tiles.iter().filter(|t| t.selected == Some(true)).map(|t| t.label.as_str()).collect::<Vec<_>>(), ["Storefront"]);
        // Square tiles side by side, in a grid
        let (a, b) = (h.get(Role::ListBoxOption, "Storefront").rect, h.get(Role::ListBoxOption, "Docs").rect);
        assert!((a.width() - a.height()).abs() < 1.0 && a.min.y == b.min.y && b.min.x > a.max.x, "{a:?} {b:?}");
        h.click(Role::ListBoxOption, "Task Proxy App").step();
        assert_eq!(*chosen.borrow(), 2);
        assert!(h.query(Role::ListBoxOption, "Docs").is_none(), "closed once picked");
        assert_eq!(h.get(Role::ComboBox, "Project").value.as_deref(), Some("Task Proxy App"));
        assert_eq!(h.focused().map(|n| n.role), Some(Role::ComboBox), "focus back on the field");
    }

    #[test]
    fn many_options_get_a_filter_that_narrows_the_tiles() {
        let names = many();
        let mut h = Harness::new(move |ui| {
            let refs: Vec<&str> = names.iter().map(String::as_str).collect();
            let mut at = 0;
            ui.tile_select("Project", &mut at, &refs, |_, _, _, _| 0.0);
        });
        h.set_size(vec2(1200.0, 900.0)).step();
        h.click(Role::ComboBox, "Project").step();
        assert_eq!(h.all(Role::ListBoxOption).len(), 20);
        assert_eq!(h.focused().map(|n| n.label), Some(String::from("Filter the options")), "typing goes to the filter");
        h.type_text("1").step();
        let left: Vec<String> = h.all(Role::ListBoxOption).into_iter().map(|n| n.label).collect();
        assert_eq!(left, ["Project 01", "Project 10", "Project 11", "Project 12", "Project 13", "Project 14", "Project 15", "Project 16", "Project 17", "Project 18", "Project 19"]);
        // Down from the filter goes to the first tile, Enter picks it
        h.press(Key::Down).step();
        assert_eq!(h.focused().map(|n| n.label), Some(String::from("Project 01")));
    }

    #[test]
    fn keys_move_through_the_grid_by_row_and_column_and_pick_or_close() {
        let chosen = Rc::new(RefCell::new(0usize));
        let seen = chosen.clone();
        let names: Vec<String> = (0..8).map(|i| format!("Option {i}")).collect();
        let mut h = Harness::new(move |ui| {
            let refs: Vec<&str> = names.iter().map(String::as_str).collect();
            ui.tile_select("Choice", &mut seen.borrow_mut(), &refs, |_, _, _, _| 0.0);
        });
        h.set_size(vec2(1200.0, 900.0)).step();
        h.focus(Role::ComboBox, "Choice").step();
        h.press(Key::Down).steps(2);
        // 8 options in 4 columns; focus starts on the one chosen
        assert_eq!(h.focused().map(|n| n.label), Some(String::from("Option 0")));
        h.press(Key::Right).step();
        h.press(Key::Down).step();
        assert_eq!(h.focused().map(|n| n.label), Some(String::from("Option 5")));
        h.press(Key::End).step();
        assert_eq!(h.focused().map(|n| n.label), Some(String::from("Option 7")));
        h.press(Key::Enter).step();
        assert_eq!(*chosen.borrow(), 7);
        assert!(h.query(Role::ListBoxOption, "Option 1").is_none());
        // Escape closes it without a change
        h.press(Key::Down).steps(2);
        assert!(h.query(Role::ListBoxOption, "Option 1").is_some());
        h.press(Key::Escape).step();
        assert!(h.query(Role::ListBoxOption, "Option 1").is_none());
        assert_eq!(*chosen.borrow(), 7);
    }

    #[test]
    fn a_press_outside_closes_it_and_pictures_and_badges_are_asked_for_each_option() {
        let asked = Rc::new(RefCell::new(Vec::new()));
        let seen = asked.clone();
        let mut h = Harness::new(move |ui| {
            let mut at = 1;
            ui.tile_select("Project", &mut at, &FEW, |_, i, part, _| {
                seen.borrow_mut().push((i, part));
                0.0
            });
        });
        h.set_size(vec2(900.0, 700.0)).step();
        assert!(asked.borrow().contains(&(1, TilePart::Picture)) && asked.borrow().contains(&(1, TilePart::Badge)), "the field's");
        h.click(Role::ComboBox, "Project").step();
        asked.borrow_mut().clear();
        h.step();
        for i in 0..4 {
            assert!(asked.borrow().contains(&(i, TilePart::Picture)) && asked.borrow().contains(&(i, TilePart::Badge)), "tile {i}");
        }
        h.click_at(vec2(890.0, 690.0)).step();
        assert!(h.query(Role::ListBoxOption, "Docs").is_none());
    }

    #[test]
    fn a_tiles_badge_is_drawn_over_its_picture() {
        let asked = Rc::new(RefCell::new(Vec::new()));
        let seen = asked.clone();
        let mut h = Harness::new(move |ui| {
            let mut at = 1;
            ui.tile_select("Project", &mut at, &FEW, |_, i, part, _| {
                seen.borrow_mut().push((i, part));
                if part == TilePart::Badge { 40.0 } else { 0.0 }
            });
        });
        h.set_size(vec2(900.0, 700.0)).step();
        h.click(Role::ComboBox, "Project").step();
        asked.borrow_mut().clear();
        h.step();
        let asked = asked.borrow();
        // (The chosen one is asked for the field first, then its tile: the last ask is the tile's)
        let at = |i, part| asked.iter().rposition(|(n, p)| *n == i && *p == part).expect("asked");
        for i in 0..4 {
            assert!(at(i, TilePart::Badge) > at(i, TilePart::Picture), "tile {i}'s badge is drawn after its picture");
        }
    }

    #[test]
    fn the_fields_badge_may_stick_out_of_it_as_a_count_over_a_corner_does() {
        let seen = Rc::new(RefCell::new(None));
        let kept = seen.clone();
        let mut h = Harness::new(move |ui| {
            ui.add_space(40.0);
            let mut at = 0;
            ui.horizontal(|ui| {
                ui.tile_select("", &mut at, &FEW, |ui, _, part, row| {
                    if part == TilePart::Badge && kept.borrow().is_none() {
                        *kept.borrow_mut() = Some((ui.clip_rect(), row));
                    }
                    0.0
                });
            });
        });
        h.set_size(vec2(600.0, 400.0)).step();
        let (clip, row) = seen.borrow().expect("asked for its badge");
        // (A count's bubble over an icon's top right corner reaches above and right of the field)
        let bubble = Rect::from_min_size(vec2(row.max.x - 10.0, row.min.y - 8.0), vec2(16.0, 14.0));
        assert!(clip.contains(bubble.min) && clip.contains(bubble.max), "clipped to {clip:?}, the field's row {row:?}");
    }

    #[test]
    fn the_name_and_badges_share_one_line_inside_the_fields_padding_and_the_name_ends_with_an_ellipsis() {
        let rows = Rc::new(RefCell::new(Vec::new()));
        let kept = rows.clone();
        let mut h = Harness::new(move |ui| {
            let mut at = 2;
            ui.tile_select("", &mut at, &FEW, |_, _, part, row| {
                if part == TilePart::Badge {
                    kept.borrow_mut().push(row);
                    return 120.0;
                }
                0.0
            });
        });
        h.set_size(vec2(220.0, 400.0)).step();
        let field = h.get(Role::ComboBox, "").rect;
        let badges = *rows.borrow().last().unwrap();
        // At least 2em tall, the badges on the field's one line, inside its padding
        assert!(field.height() >= crate::theme::Theme::default().text_size * 2.0 - 0.5, "{field:?}");
        assert!((badges.center().y - field.center().y).abs() < 0.5 && badges.min.y > field.min.y && badges.max.y < field.max.y, "{badges:?} in {field:?}");
    }

    #[test]
    fn in_a_row_the_field_is_as_wide_as_the_option_it_shows() {
        let mut h = Harness::new(|ui| {
            ui.horizontal(|ui| {
                let mut at = 0;
                ui.tile_select("", &mut at, &["Export", "Save Web UI Markdown as a file"], |_, _, _, _| 0.0);
                ui.button("After");
            });
        });
        h.set_size(vec2(900.0, 300.0)).step();
        let field = h.get(Role::ComboBox, "").rect;
        let wide = h.ctx().fonts.layout("Save Web UI Markdown as a file", crate::text::FontId::DEFAULT, crate::theme::Theme::default().text_size, None).size.x;
        assert!(field.width() < wide, "sized to Export, not the widest option: {field:?}");
        assert!(h.get(Role::Button, "After").rect.min.x >= field.max.x);
    }

    /// In a row narrower than its label and field, the field stays in the room, its label giving way and ending with
    /// "…" (it ran on under the field, which ran past the row), and the placeholder ends with "…" inside the field (cut
    /// off mid-letter at its edge); their whole texts are their tooltips.
    #[test]
    fn in_a_narrow_row_the_label_and_placeholder_end_with_an_ellipsis_inside_it() {
        const LABEL: &str = "Which of the project's servers runs it";
        const PLACEHOLDER: &str = "Choose one of the project's servers";
        let mut h = Harness::new(|ui| {
            ui.horizontal(|ui| {
                let mut none = 9;
                let look = TileSelect { placeholder: PLACEHOLDER, width_chars: Some(30.0), ..Default::default() };
                ui.tile_select_with(LABEL, &mut none, &FEW, look, |_, _, _, _| 0.0);
            });
        });
        h.ctx().set_separate_popups(true);
        h.set_size(vec2(260.0, 300.0)).step();
        let field = h.get(Role::ComboBox, LABEL);
        assert!(field.rect.max.x <= 260.5 && field.rect.width() > 60.0, "the field in the room: {:?}", field.rect);
        assert_eq!(field.description.as_deref(), Some(PLACEHOLDER), "the placeholder cut short as its tooltip");
        assert!(h.output().popups.is_empty());
        h.hover_at(vec2(12.0, field.rect.center().y));
        h.pass_time(2.0).step();
        assert_eq!(h.output().popups.len(), 1, "the label's tooltip");
    }

    /// With `width_chars`, a field in a row keeps its width whatever it shows, ending a long name with "…", so what
    /// follows stays where it was.
    #[test]
    fn in_a_row_a_field_given_a_width_in_characters_keeps_it() {
        let fields = |at: usize| {
            let mut h = Harness::new(move |ui| {
                ui.horizontal(|ui| {
                    let mut at = at;
                    let look = TileSelect { width_chars: Some(20.0), ..Default::default() };
                    ui.tile_select_with("Run", &mut at, &["A", "Save Web UI Markdown as a file and more"], look, |_, _, _, _| 0.0);
                    ui.button("After");
                });
            });
            h.set_size(vec2(1200.0, 300.0)).step();
            (h.get(Role::ComboBox, "Run").rect, h.get(Role::Button, "After").rect)
        };
        let (short, after_short) = fields(0);
        let (long, after_long) = fields(1);
        assert!((short.width() - long.width()).abs() < 0.5, "{short:?} and {long:?}");
        assert!((after_short.min.x - after_long.min.x).abs() < 0.5);
    }
}
