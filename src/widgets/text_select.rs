//! Selecting the text of labels, headings and rich text (markdown included) with the mouse, as a
//! browser does with a page's text: press on text and drag to select part of it, across lines
//! and across the text widgets of one region (a root UI, a popup, or `Ui::text_region`), in the
//! order they're drawn; a double click selects a word, a triple click its line; Shift with a
//! click extends the selection; Ctrl+C (Cmd+C on macOS), or Copy in the context menu of the
//! selected text, copies it, each widget's text on a line of its own; a press elsewhere (a
//! button included) clears it, as does Escape.
//!
//! Every text widget takes part without the app asking (`Ui::unselectable_text` leaves some
//! out). Text drawn as part of a control (a button's, a tab's, a menu item's) isn't selectable,
//! and a press taken by a widget (a button, a link, a list's row) selects nothing: a drag from
//! one doesn't select. Rich text made `selectable(true)` has its own selection, with the
//! keyboard too, and isn't part of this one.
//!
//! What it costs: nothing is kept or looked at while nothing is selected, but in the frame a
//! button is pressed, when each text widget notes where it was drawn (and the one pressed, its
//! text, which a double click needs). While something is selected, or a press is held, each notes where it
//! was drawn every frame, and its text only in a frame that copies.
//!
//! ```
//! use fabric_ui::{Harness, Key, Modifiers, Role, vec2};
//!
//! let mut h = Harness::new(|ui| {
//!     ui.label("First line");
//!     ui.label("Second line");
//! });
//! let (a, b) = (h.get(Role::Label, "First line").rect, h.get(Role::Label, "Second line").rect);
//! h.drag_at(vec2(a.min.x + 1.0, a.center().y), vec2(b.max.x - 1.0, b.center().y), 4);
//! h.shortcut(Modifiers::COMMAND, Key::C);
//! assert_eq!(h.take_copied().as_deref(), Some("First line\nSecond line"));
//! ```

use super::text_edit::word_at;
use crate::context::{Context, Id};
use crate::geom::{Rect, Vec2, vec2};
use crate::input::{InputEvent, Key};
use crate::text::Galley;
use crate::ui::{DRAG_THRESHOLD, MULTI_CLICK_DISTANCE, MULTI_CLICK_TIME, Response, Ui};
use std::collections::HashMap;
use std::sync::Arc;

/// A place in a text widget's text: the widget, and the character the place is before.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
struct Spot {
    id: Id,
    char: usize,
}

/// A text widget drawn this frame, as selecting needs it.
struct Entry {
    id: Id,
    region: Id,
    /// Where its text's top left is drawn, and what of it the pointer can reach.
    origin: Vec2,
    hit: Rect,
    galley: Arc<Galley>,
    /// The pointer is over it, nothing over it or holding a press.
    hovered: bool,
    /// Its text, in a frame that needs it (`want_text`).
    text: Option<String>,
}

impl Entry {
    /// Its characters as laid out.
    fn len(&self) -> usize {
        self.galley.rows.last().map_or(0, |r| r.char_start + r.spans.len())
    }

    /// The character nearest `p`: before its first above it, after its last below it.
    fn char_near(&self, p: Vec2) -> usize {
        let local = p - self.origin;
        if local.y < 0.0 {
            0
        } else if local.y >= self.galley.size.y {
            self.len()
        } else {
            self.galley.char_at(local)
        }
    }
}

/// The selection of text outside fields, shared by every text widget (see the module's docs).
#[derive(Default)]
pub(crate) struct TextSelect {
    /// Where the selection started and where it ends: equal (or None) when nothing is selected.
    anchor: Option<Spot>,
    cursor: Option<Spot>,
    /// The region it's in: a drag goes on only over text of the same region.
    region: Option<Id>,
    /// A press on text is held: the selection's end follows the pointer once it's moved past the
    /// drag threshold (`dragging`), so a tremor selects nothing.
    held: bool,
    dragging: bool,
    /// Presses in quick succession on one text: 1, then 2 (a word), then 3 (a line).
    clicks: u32,
    last_press: f64,
    press_pos: Vec2,
    press_number: u64,
    press_id: Option<Id>,
    /// This frame's text widgets are noted (`recording`), with their texts (`want_text`).
    recording: bool,
    want_text: bool,
    /// A press this frame: the text under it is noted (a double click needs its words).
    pressing: bool,
    entries: Vec<Entry>,
    /// What of each widget's text is selected, in characters, as last worked out: drawn
    /// highlighted the next frame.
    ranges: HashMap<Id, (usize, usize)>,
    /// Copy was chosen in the selection's context menu: copied at the end of the next frame,
    /// whose texts are noted.
    copy_asked: bool,
    /// Widgets pressed this frame that let a press on text over them select it (a list's rows
    /// that aren't chosen), noted only while text widgets are.
    through: Vec<Id>,
    /// Frames in a row neither end of the selection was drawn in: after two, it's gone (another
    /// page shown).
    unseen: u8,
}

impl TextSelect {
    /// Whether some text is selected.
    fn has_selection(&self) -> bool {
        matches!((self.anchor, self.cursor), (Some(a), Some(c)) if a != c)
    }

    /// Whether text is being selected or is selected: each text widget it runs over is needed, in view or not.
    pub(crate) fn in_use(&self) -> bool {
        self.held || self.has_selection()
    }

    fn clear(&mut self) {
        self.anchor = None;
        self.cursor = None;
        self.region = None;
        self.held = false;
        self.dragging = false;
        self.ranges.clear();
    }
}

/// The start of a frame: whether its text widgets are noted, and their texts.
pub(crate) fn begin_frame(ctx: &mut Context) {
    let input = &ctx.input;
    let s = &mut ctx.text_select;
    s.entries.clear();
    s.through.clear();
    let pressed = input.primary.pressed;
    let copy_key = input.modifiers.command && !input.modifiers.alt && input.events.contains(&InputEvent::Key(Key::C));
    let selected = s.has_selection();
    s.recording = pressed || s.held || selected || s.copy_asked;
    s.want_text = selected && (copy_key || s.copy_asked);
    s.pressing = pressed;
}

/// The line round character `i` of `text` (a triple click): from the line break before it to
/// the one after, which isn't included.
fn line_at(text: &str, i: usize) -> (usize, usize) {
    let chars: Vec<char> = text.chars().collect();
    let i = i.min(chars.len());
    let a = chars[..i].iter().rposition(|c| *c == '\n').map_or(0, |p| p + 1);
    let b = chars[i..].iter().position(|c| *c == '\n').map_or(chars.len(), |p| i + p);
    (a, b.max(a))
}

/// Characters `a..b` of `text`.
fn chars_of(text: &str, a: usize, b: usize) -> &str {
    let byte = |c: usize| text.char_indices().nth(c).map_or(text.len(), |(i, _)| i);
    let from = byte(a);
    let to = from + text[from..].char_indices().nth(b.saturating_sub(a)).map_or(text.len() - from, |(i, _)| i);
    &text[from..to]
}

/// The end of a frame: a press on text starts a selection (or clears one), a held press moves
/// its end, Ctrl+C or the context menu's Copy copies it, and what of each widget is selected is
/// worked out for the next frame.
pub(crate) fn end_frame(ctx: &mut Context) {
    if !ctx.text_select.recording {
        return;
    }
    let entries = std::mem::take(&mut ctx.text_select.entries);
    let pointer = ctx.input.pointer;
    let (primary, modifiers) = (ctx.input.primary, ctx.input.modifiers);
    let before = (ctx.text_select.anchor, ctx.text_select.cursor);
    if primary.pressed {
        press(ctx, &entries, pointer);
    }
    let s = &mut ctx.text_select;
    // A held press, past the threshold from where it was pressed, moves the selection's end to
    // the text nearest the pointer, in its region
    if s.held
        && !primary.pressed
        && let (Some(p), Some(region)) = (pointer, s.region)
    {
        s.dragging |= (p - s.press_pos).length() > DRAG_THRESHOLD;
        if s.dragging
            && let Some(spot) = spot_near(&entries, region, p)
        {
            s.cursor = Some(spot);
        }
    }
    if !primary.down {
        s.held = false;
        s.dragging = false;
    }
    // Ctrl+C, or Copy chosen in the menu last frame: copied, when nothing took the key (Copy
    // chosen this frame is copied next frame, whose texts are noted). Read at the frame's end,
    // after every widget had its turn at the gate, as drag and drop's Escape is: only a key no
    // widget took is the page's
    let copy_key = modifiers.command && !modifiers.alt && ctx.input.events.contains(&InputEvent::Key(Key::C)); // input gate: exempt
    if s.has_selection() && (copy_key || s.copy_asked) && s.want_text {
        if copy_key {
            ctx.consume_key(Key::C); // input gate: exempt
        }
        let s = &mut ctx.text_select;
        s.copy_asked = false;
        if let Some(text) = selected_text(s, &entries) {
            ctx.output.copied_text = Some(text);
        }
    }
    let s = &mut ctx.text_select;
    s.copy_asked &= s.has_selection();
    // Escape no widget took clears it (read at the frame's end, as Ctrl+C above)
    if s.has_selection() && !s.held && ctx.input.events.contains(&InputEvent::Key(Key::Escape)) { // input gate: exempt
        ctx.consume_key(Key::Escape); // input gate: exempt
        ctx.text_select.clear();
    }
    let s = &mut ctx.text_select;
    // What's selected of each widget, for the next frame
    let ranges = ranges_of(s, &entries);
    match ranges {
        Some(r) => {
            s.unseen = 0;
            s.ranges = r;
        }
        None if s.has_selection() => {
            s.unseen = s.unseen.saturating_add(1);
            if s.unseen >= 2 {
                s.clear();
            }
        }
        None => s.ranges.clear(),
    }
    let s = &ctx.text_select;
    if (s.anchor, s.cursor) != before {
        ctx.output.needs_repaint = true;
    }
    if s.held {
        ctx.output.wants_pointer = true;
    }
    if s.has_selection() {
        // (Ctrl+C is for it, with no widget focused)
        ctx.output.wants_keyboard = true;
    }
    ctx.text_select.entries = entries;
    ctx.text_select.entries.clear();
}

/// A primary press this frame: on text no widget took, a selection starts there (a word on a
/// double click, a line on a triple, extended with Shift); anywhere else, a widget (a button, a
/// field) included, the selection goes, as a browser's does. A press on a popup (the selection's
/// context menu) leaves it.
fn press(ctx: &mut Context, entries: &[Entry], pointer: Option<Vec2>) {
    let Some(p) = pointer else { return };
    let mem = &ctx.memory;
    // (Only where a popup takes the pointer: a floating bubble's area or the gaps between toasts
    // are the page's)
    let on_popup = crate::context::on_popup_in(&mem.popup_rects, &mem.popup_hits, p);
    let taken = mem.active.is_some_and(|a| !ctx.text_select.through.contains(&a));
    let (number, now, shift) = (mem.presses, ctx.input.click_time(), ctx.input.modifiers.shift);
    let s = &mut ctx.text_select;
    if taken {
        if !on_popup {
            s.clear();
        }
        return;
    }
    let Some(e) = entries.iter().rev().find(|e| e.hovered && e.hit.contains(p)) else {
        if !on_popup {
            s.clear();
        }
        return;
    };
    let again = s.press_id == Some(e.id) && s.press_number + 1 == number && (0.0..MULTI_CLICK_TIME).contains(&(now - s.last_press)) && (p - s.press_pos).length() < MULTI_CLICK_DISTANCE;
    s.clicks = if again { s.clicks % 3 + 1 } else { 1 };
    (s.last_press, s.press_pos, s.press_number, s.press_id) = (now, p, number, Some(e.id));
    let c = e.char_near(p);
    let text = e.text.as_deref().unwrap_or("");
    let (a, b) = match s.clicks {
        2 => word_at(text, e.galley.char_under(p - e.origin).unwrap_or(c)),
        3 => line_at(text, c),
        _ => (c, c),
    };
    let extend = s.clicks == 1 && shift && s.region == Some(e.region) && s.anchor.is_some();
    if !extend {
        s.anchor = Some(Spot { id: e.id, char: a });
    }
    s.cursor = Some(Spot { id: e.id, char: b });
    s.region = Some(e.region);
    s.held = s.clicks == 1;
    s.dragging = false;
}

/// The place in region `region`'s text nearest `p`: in the text it's over, or else the nearest
/// text across on its row, or else the nearest above or below it.
fn spot_near(entries: &[Entry], region: Id, p: Vec2) -> Option<Spot> {
    let gap = |e: &Entry| {
        let r = e.hit;
        let dx = (r.min.x - p.x).max(p.x - r.max.x).max(0.0);
        let dy = (r.min.y - p.y).max(p.y - r.max.y).max(0.0);
        // (Text level with the pointer first, then the nearest above or below)
        (dy, dx)
    };
    let e = entries
        .iter()
        .filter(|e| e.region == region && e.hit.is_positive())
        .min_by(|a, b| gap(a).partial_cmp(&gap(b)).unwrap_or(std::cmp::Ordering::Equal))?;
    // (Kept to what the pointer can reach of it across, as a text cut off by its clip shows)
    let at = vec2(p.x.clamp(e.hit.min.x, e.hit.max.x), p.y);
    Some(Spot { id: e.id, char: e.char_near(at) })
}

/// What of each text widget drawn this frame is selected, in characters, in the order they
/// were drawn; None when either end of the selection wasn't drawn.
fn ranges_of(s: &TextSelect, entries: &[Entry]) -> Option<HashMap<Id, (usize, usize)>> {
    let (Some(anchor), Some(cursor), Some(region)) = (s.anchor, s.cursor, s.region) else { return None };
    let shown: Vec<&Entry> = entries.iter().filter(|e| e.region == region).collect();
    let ia = shown.iter().position(|e| e.id == anchor.id)?;
    let ic = shown.iter().position(|e| e.id == cursor.id)?;
    let (from, to) = if (ia, anchor.char) <= (ic, cursor.char) { ((ia, anchor.char), (ic, cursor.char)) } else { ((ic, cursor.char), (ia, anchor.char)) };
    let mut out = HashMap::new();
    for (i, e) in shown.iter().enumerate().take(to.0 + 1).skip(from.0) {
        let a = if i == from.0 { from.1 } else { 0 };
        let b = if i == to.0 { to.1 } else { e.len() };
        if a < b {
            out.insert(e.id, (a, b));
        }
    }
    Some(out)
}

/// The selected text, each widget's part on a line of its own; None when a part's text wasn't
/// noted.
fn selected_text(s: &TextSelect, entries: &[Entry]) -> Option<String> {
    let region = s.region?;
    let ranges = ranges_of(s, entries)?;
    let mut parts = Vec::new();
    for e in entries.iter().filter(|e| e.region == region) {
        let Some(&(a, b)) = ranges.get(&e.id) else { continue };
        let text = e.text.as_deref()?;
        // (All of a text cut short with "…" is its whole text)
        parts.push(if a == 0 && b >= e.len() { text } else { chars_of(text, a, b) });
    }
    (!parts.is_empty()).then(|| parts.join("\n"))
}

impl Ui<'_> {
    /// Text placed by `f` is selected apart from the rest of this UI's: a drag in it selects only
    /// its text.
    pub fn text_region<R>(&mut self, id_source: impl std::hash::Hash, f: impl FnOnce(&mut Ui) -> R) -> R {
        let saved = self.text_region;
        self.text_region = Some(self.id.with(("text region", id_source)));
        let r = f(self);
        self.text_region = saved;
        r
    }

    /// Text placed by `f` is selected in the region `id`, which the app makes (`make_id` outside
    /// a list): text in every row of a list's column, say, selected apart from the other column's.
    pub fn text_region_id<R>(&mut self, id: Id, f: impl FnOnce(&mut Ui) -> R) -> R {
        let saved = self.text_region;
        self.text_region = Some(id);
        let r = f(self);
        self.text_region = saved;
        r
    }

    /// Text placed by `f` can't be selected (text that's part of a control the app drew).
    pub fn unselectable_text<R>(&mut self, f: impl FnOnce(&mut Ui) -> R) -> R {
        let saved = self.text_region.take();
        let r = f(self);
        self.text_region = saved;
        r
    }

    /// A press on widget `id` (drawn this frame) doesn't keep the text over it from being
    /// selected: a press there on text selects as on text with nothing round it, and the widget
    /// still sees it (a row of a list that isn't chosen, which takes focus for the keys).
    pub fn let_text_select(&mut self, id: Id) {
        let s = &mut self.ctx.text_select;
        if s.recording && self.ctx.input.primary.pressed {
            s.through.push(id);
        }
    }

    /// Text an app draws itself over widget `r` taking part in the selection as a label's does:
    /// called before `galley` is painted at `origin` (its selected part is drawn highlighted
    /// under it), it returns the part selected, for `r`'s screen reader node.
    pub fn select_painted(&mut self, r: &Response, origin: Vec2, galley: &Galley, text: &str) -> Option<(usize, usize)> {
        self.selectable_text(r, origin, galley, || Arc::new(galley.clone()), || text.to_string())
    }

    /// Text an app lays out and places itself (as `paint_galley` draws it), selected and copied
    /// as a label's is: `galley` is drawn at `origin` in `color`, and its screen reader node is a
    /// `role` saying `text`. Text drawn as part of a control belongs in `paint_galley`.
    pub fn selectable_galley(&mut self, origin: Vec2, galley: &Galley, color: crate::geom::Color, role: crate::access::Role, text: &str) -> Response {
        let rect = Rect::from_min_size(origin, galley.size);
        let id = self.next_id();
        let r = self.interact(rect, id, crate::ui::Sense::HOVER);
        let selected = self.select_painted(&r, origin, galley, text);
        self.paint_galley(origin, galley, color);
        self.access(&r, role, text).text_selection = selected;
        r
    }

    /// A text widget's part in the selection, before its text is drawn: its selected part drawn
    /// highlighted (and returned), its place noted while that's needed (`shared` and `text`
    /// asked for only then), the text cursor over it, and Copy in its context menu while it's
    /// selected. `galley` is drawn at `origin`; `r` is the widget's.
    pub(crate) fn selectable_text(&mut self, r: &Response, origin: Vec2, galley: &Galley, shared: impl FnOnce() -> Arc<Galley>, text: impl FnOnce() -> String) -> Option<(usize, usize)> {
        let region = self.text_region?;
        let s = &self.ctx.text_select;
        let range = if s.ranges.is_empty() { None } else { s.ranges.get(&r.id).copied() };
        if s.recording {
            let text = (s.want_text || (s.pressing && r.hovered)).then(text);
            let hit = r.rect.intersect(&self.clip);
            let entry = Entry { id: r.id, region, origin, hit, galley: shared(), hovered: r.hovered, text };
            self.ctx.text_select.entries.push(entry);
        }
        if let Some((a, b)) = range {
            paint_selected(self, origin, galley, a, b);
            // Copy, in the context menu of the selected text
            let menu = Response { id: r.id.with("text select"), ..*r };
            self.context_menu(&menu, |ui| {
                if ui.menu_item("Copy").clicked() {
                    ui.ctx.text_select.copy_asked = true;
                    ui.ctx.output.needs_repaint = true;
                }
            });
        }
        if r.hovered && self.ctx.output.cursor == crate::context::CursorIcon::Default {
            self.set_cursor_icon(crate::context::CursorIcon::Text);
        }
        range
    }
}

/// Characters `a..b` of `galley` (drawn at `origin`) highlighted, on the rows in view.
fn paint_selected(ui: &mut Ui, origin: Vec2, galley: &Galley, a: usize, b: usize) {
    let (top, bottom) = (ui.clip.min.y - origin.y, ui.clip.max.y - origin.y);
    let ra = galley.rows.partition_point(|r| r.y + r.height <= top);
    let rb = galley.rows.partition_point(|r| r.y < bottom).max(ra);
    if ra >= rb {
        return;
    }
    let last = &galley.rows[rb - 1];
    let (va, vb) = (a.max(galley.rows[ra].char_start), b.min(last.char_start + last.spans.len()));
    let color = ui.theme().selection;
    for sr in galley.selection_rects(va, vb) {
        ui.paint_rect(sr.translate(origin), color, 2.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{ButtonState, Modifiers};
    use crate::{Harness, RichText, Role, UiInput};

    /// A point on `rect`'s row, `x` in from its left.
    fn at(rect: Rect, x: f32) -> Vec2 {
        vec2(rect.min.x + x, rect.center().y)
    }

    fn copy(h: &mut Harness<'_, impl Sized>) -> Option<String> {
        h.shortcut(Modifiers::COMMAND, Key::C);
        h.take_copied()
    }

    #[test]
    fn dragging_across_two_labels_selects_and_copies_both_parts_on_lines_of_their_own() {
        let mut h = Harness::new(|ui| {
            ui.label("Alpha beta");
            ui.wrapped_label("Gamma delta");
        });
        let (a, b) = (h.get(Role::Label, "Alpha beta").rect, h.get(Role::Label, "Gamma delta").rect);
        // From inside the first's "beta" to inside the second's "Gamma"
        let x6 = a.width() * 6.0 / 10.0;
        h.drag_at(at(a, x6), at(b, b.width() * 3.0 / 11.0), 4);
        let copied = copy(&mut h).expect("copied");
        let (first, second) = copied.split_once('\n').expect("two lines");
        assert!("Alpha beta".ends_with(first) && first.len() < 10 && !first.is_empty(), "{copied:?}");
        assert!("Gamma delta".starts_with(second) && second.len() < 11 && !second.is_empty(), "{copied:?}");
        assert_eq!(h.get(Role::Label, "Gamma delta").text_selection, Some((0, second.chars().count())), "told to screen readers");
        // From the second back to the first: the same, in reading order
        h.drag_at(vec2(b.max.x - 1.0, b.center().y), vec2(a.min.x + 1.0, a.center().y), 4);
        assert_eq!(copy(&mut h).as_deref(), Some("Alpha beta\nGamma delta"));
    }

    #[test]
    fn a_selection_takes_every_text_between_its_ends_headings_and_rich_text_included() {
        let mut h = Harness::new(|ui| {
            ui.label("Before");
            ui.heading("Title");
            ui.rich_label(&RichText::new().text("Some ").bold("bold").text(" words"));
            ui.small("After");
        });
        let (a, b) = (h.get(Role::Label, "Before").rect, h.get(Role::Label, "After").rect);
        h.drag_at(vec2(a.min.x + 0.5, a.center().y), vec2(b.max.x + 20.0, b.center().y), 6);
        assert_eq!(copy(&mut h).as_deref(), Some("Before\nTitle\nSome bold words\nAfter"));
    }

    #[test]
    fn a_double_click_selects_a_word_and_a_triple_click_its_line() {
        let mut h = Harness::new(|ui| {
            ui.wrapped_label("one two three\nfour five");
        });
        let r = h.get(Role::Label, "one two three\nfour five").rect;
        // On "two" (the first row's middle)
        let p = vec2(r.min.x + r.width() * 0.35, r.min.y + 4.0);
        h.click_at(p).click_at(p);
        assert_eq!(copy(&mut h).as_deref(), Some("two"));
        // (Long enough after the double click for these to count afresh)
        h.steps(60);
        h.click_at(p).click_at(p).click_at(p);
        assert_eq!(copy(&mut h).as_deref(), Some("one two three"));
    }

    #[test]
    fn a_click_elsewhere_or_escape_clears_the_selection() {
        let mut h = Harness::new(|ui| {
            ui.label("Some text here");
            ui.add_space(40.0);
            ui.label("End");
        });
        let r = h.get(Role::Label, "Some text here").rect;
        h.drag_at(at(r, 1.0), vec2(r.max.x - 1.0, r.center().y), 4);
        assert_eq!(copy(&mut h).as_deref(), Some("Some text here"));
        // A click on nothing
        h.click_at(vec2(r.min.x + 2.0, r.max.y + 20.0));
        assert_eq!(copy(&mut h), None);
        assert_eq!(h.get(Role::Label, "Some text here").text_selection, None);
        h.drag_at(at(r, 1.0), vec2(r.max.x - 1.0, r.center().y), 4);
        h.press(Key::Escape);
        assert_eq!(copy(&mut h), None);
    }

    /// A popup over the page that takes the pointer only on parts of it (a floating bubble): a press beside them is
    /// the page's, and clears the selection (2026-12-07: it was taken as a press on a popup, which keeps it).
    #[test]
    fn a_click_beside_a_floating_bubble_clears_the_selection() {
        let mut h = Harness::new(|ui| {
            ui.label("Some text here");
            ui.add_space(40.0);
            ui.label("End");
            let whole = ui.max_rect();
            let bubble = Rect::from_min_size(whole.max - vec2(60.0, 30.0), vec2(50.0, 20.0));
            ui.floating_parts("bubble", whole, |_| ((), vec![bubble]));
        });
        let r = h.get(Role::Label, "Some text here").rect;
        h.drag_at(at(r, 1.0), vec2(r.max.x - 1.0, r.center().y), 4);
        assert_eq!(copy(&mut h).as_deref(), Some("Some text here"));
        h.click_at(vec2(r.min.x + 2.0, r.max.y + 20.0));
        assert_eq!(copy(&mut h), None);
    }

    #[test]
    fn a_link_still_clicks_and_a_press_on_its_text_beside_it_selects() {
        let mut h = Harness::new_state(
            |ui, opened: &mut Option<String>| {
                if let Some(url) = ui.rich_label(&RichText::new().text("See the guide ").link("here", "https://example.com/guide")).clicked_link {
                    *opened = Some(url);
                }
            },
            None,
        );
        h.click(Role::Link, "here");
        assert_eq!(h.state().as_deref(), Some("https://example.com/guide"));
        assert_eq!(copy(&mut h), None, "a click on a link selects nothing");
        let r = h.get(Role::Paragraph, "See the guide here").rect;
        h.drag_at(at(r, 1.0), vec2(r.max.x - 1.0, r.center().y), 4);
        assert_eq!(copy(&mut h).as_deref(), Some("See the guide here"));
    }

    #[test]
    fn a_drag_from_a_button_selects_nothing_and_a_button_still_clicks() {
        let mut h = Harness::new_state(
            |ui, n: &mut u32| {
                if ui.button("Press").clicked() {
                    *n += 1;
                }
                ui.label("Words below");
            },
            0,
        );
        let (b, l) = (h.get(Role::Button, "Press").rect, h.get(Role::Label, "Words below").rect);
        h.drag_at(b.center(), vec2(l.max.x - 1.0, l.center().y), 4);
        assert_eq!(copy(&mut h), None);
        h.click(Role::Button, "Press");
        assert_eq!(*h.state(), 1);
    }

    #[test]
    fn a_click_on_a_button_clears_the_selection_and_still_clicks() {
        let mut h = Harness::new_state(
            |ui, n: &mut u32| {
                ui.label("Some text here");
                if ui.button("Press").clicked() {
                    *n += 1;
                }
            },
            0,
        );
        let r = h.get(Role::Label, "Some text here").rect;
        h.drag_at(at(r, 1.0), vec2(r.max.x - 1.0, r.center().y), 4);
        assert_eq!(copy(&mut h).as_deref(), Some("Some text here"));
        h.click(Role::Button, "Press");
        assert_eq!(*h.state(), 1);
        assert_eq!(copy(&mut h), None);
        assert_eq!(h.get(Role::Label, "Some text here").text_selection, None);
    }

    #[test]
    fn text_an_app_places_itself_is_selected_and_copied_as_a_labels_is() {
        let mut h = Harness::new(|ui| {
            let galley = ui.layout_text("Push rejected by remote", 16.0, None);
            let place = ui.cursor() + vec2(30.0, 4.0);
            let color = ui.theme().text;
            ui.selectable_galley(place, &galley, color, Role::Label, "Push rejected by remote");
        });
        let r = h.get(Role::Label, "Push rejected by remote").rect;
        h.drag_at(at(r, 0.5), vec2(r.max.x - 0.5, r.center().y), 4);
        assert_eq!(copy(&mut h).as_deref(), Some("Push rejected by remote"));
        assert!(h.get(Role::Label, "Push rejected by remote").text_selection.is_some());
    }

    #[test]
    fn a_region_made_by_the_app_keeps_a_column_apart_across_a_lists_rows() {
        use crate::widgets::{ListOptions, Selection};
        let mut h = Harness::new_state(
            |ui, s: &mut Selection| {
                let sides = [ui.make_id("left"), ui.make_id("right")];
                ui.virtual_list("rows", ListOptions::new("Rows", 2).not_selectable(), s, |ui, row| {
                    for (k, side) in sides.iter().enumerate() {
                        let text = format!("{} {}", ["Left", "Right"][k], row.index);
                        let galley = ui.layout_text(&text, 16.0, None);
                        let place = vec2(row.rect.min.x + 150.0 * k as f32, row.rect.min.y);
                        let color = ui.theme().text;
                        ui.text_region_id(*side, |ui| ui.selectable_galley(place, &galley, color, Role::Label, &text));
                    }
                });
            },
            Selection::default(),
        );
        let (a, b) = (h.get(Role::Label, "Left 0").rect, h.get(Role::Label, "Left 1").rect);
        h.drag_at(at(a, 0.5), vec2(b.max.x - 0.5, b.center().y), 4);
        assert_eq!(copy(&mut h).as_deref(), Some("Left 0\nLeft 1"), "the right column wasn't taken along");
    }

    #[test]
    fn a_press_held_still_selects_nothing() {
        let mut h = Harness::new(|ui| {
            ui.label("Steady text");
        });
        let r = h.get(Role::Label, "Steady text").rect;
        h.drag_at(at(r, 20.0), at(r, 22.0), 2);
        assert_eq!(copy(&mut h), None);
    }

    #[test]
    fn copy_in_the_context_menu_of_selected_text_copies_it() {
        let mut h = Harness::new(|ui| {
            ui.label("Menu text");
        });
        let r = h.get(Role::Label, "Menu text").rect;
        h.drag_at(at(r, 1.0), vec2(r.max.x - 1.0, r.center().y), 4);
        h.right_click(Role::Label, "Menu text");
        h.click(Role::MenuItem, "Copy");
        assert_eq!(h.take_copied().as_deref(), Some("Menu text"));
    }

    #[test]
    fn selection_stays_in_its_region_and_unselectable_text_takes_no_part() {
        let mut h = Harness::new(|ui| {
            ui.text_region("one", |ui| ui.label("Inside"));
            ui.label("Outside");
            ui.unselectable_text(|ui| ui.label("Control"));
        });
        let (a, b) = (h.get(Role::Label, "Inside").rect, h.get(Role::Label, "Outside").rect);
        h.drag_at(at(a, 0.5), vec2(b.max.x - 1.0, b.center().y), 4);
        assert_eq!(copy(&mut h).as_deref(), Some("Inside"), "the drag stayed in its region");
        let c = h.get(Role::Label, "Control").rect;
        h.drag_at(at(c, 0.5), vec2(c.max.x - 1.0, c.center().y), 4);
        assert_eq!(copy(&mut h), None);
    }

    #[test]
    fn shift_and_a_click_extends_the_selection() {
        let mut h = Harness::new(|ui| {
            ui.label("First");
            ui.label("Second");
        });
        let (a, b) = (h.get(Role::Label, "First").rect, h.get(Role::Label, "Second").rect);
        h.click_at(at(a, 0.5));
        h.hold(Modifiers::SHIFT).click_at(vec2(b.max.x - 0.5, b.center().y)).hold(Modifiers::NONE);
        assert_eq!(copy(&mut h).as_deref(), Some("First\nSecond"));
    }

    #[test]
    fn text_in_a_list_whose_rows_arent_chosen_is_selected_and_in_one_whose_are_isnt() {
        use crate::widgets::{ListOptions, Selection};
        for choosing in [false, true] {
            let mut h = Harness::new_state(
                move |ui, sel: &mut Selection| {
                    let mut opts = ListOptions::new("Log", 3).height(200.0);
                    if !choosing {
                        opts = opts.not_selectable();
                    }
                    ui.virtual_list("log", opts, sel, |ui, row| {
                        ui.label(&format!("Line {}", row.index));
                    });
                },
                Selection::new(),
            );
            let (a, b) = (h.get(Role::Label, "Line 0").rect, h.get(Role::Label, "Line 1").rect);
            h.drag_at(at(a, 0.5), vec2(b.max.x - 0.5, b.center().y), 4);
            let want = (!choosing).then(|| "Line 0\nLine 1".to_string());
            assert_eq!(copy(&mut h), want, "rows chosen: {choosing}");
        }
    }

    #[test]
    fn nothing_is_noted_while_nothing_is_selected_or_pressed() {
        let mut h = Harness::new(|ui| {
            ui.label("Idle");
        });
        h.step();
        assert!(!h.ctx().text_select.recording);
        let p = h.get(Role::Label, "Idle").rect.center();
        h.run(UiInput { pointer: Some(p), primary: ButtonState { down: true, pressed: true, released: false }, ..Default::default() });
        assert!(h.ctx().text_select.recording, "a press notes where text is");
    }
}
