//! Dialogs over the window that hold focus until closed: modal ones dim what's behind and keep
//! the pointer and Tab from it. Escape closes one (unless told not to), and focus goes back to
//! what had it. `confirm_dialog` asks a yes-or-no question.
//!
//! Focus follows these rules with any number of dialogs open, modal or not, each drawn in
//! another's content (nested) or beside it (siblings), opened and closed in any order, several in
//! one frame included:
//!
//! 1. Dialogs stack in the order they're drawn, one drawn in another's content above it. The last
//!    modal one drawn is the modal dialog: only it, and dialogs drawn in its content, take keys,
//!    Tab, the pointer and a screen reader's requests. Everything else is behind it, non-modal
//!    dialogs drawn after it outside it included. Popups behind it (dialogs, menus, dropdowns,
//!    pickers), wherever they're drawn in the frame, are drawn under it, dimmed with the rest,
//!    and take no pointer; toasts stay over it and take the pointer where they are, keeping it
//!    from the dialog only there, and a screen reader's requests, but focus stays in the dialog:
//!    they aren't Tab stops while it's open, and a screen reader's focus doesn't reach them.
//! 2. A dialog takes focus as it opens (its default widget, else its first; a modal one with
//!    none leaves nothing focused), unless it opens behind the modal dialog, or a dialog drawn in
//!    it opened in the same frame and took focus (a non-modal one with nothing focusable takes
//!    none). Of siblings opened in one frame, the last drawn takes it.
//! 3. Each dialog keeps what had focus as it opened, to give back.
//! 4. A dialog closing (Escape, its close button, `Ui::close_dialog`, or the app) gives focus
//!    back only when focus is in it (or in a dialog drawn in it) or nothing has focus: focus in
//!    another dialog stays where it is. Focus it would give back outside the dialog it's drawn
//!    in, or behind the modal dialog it was drawn over, goes to that dialog's default or first
//!    widget instead. Other open dialogs that would give focus back into the one closing give
//!    back what it would.
//! 5. Escape closes the innermost dialog holding focus, unless it isn't closable (then it's left
//!    to the app); with nothing focused, the topmost dialog that takes keys; with focus outside
//!    every dialog, none.

use crate::access::Role;
use crate::context::{CursorIcon, Id};
use crate::geom::{Rect, Vec2, vec2};
use crate::input::Key;
use crate::paint::LayerId;
use crate::ui::{Direction, Response, Sense, Ui};

/// Where the dialogs being drawn are listed (innermost last), in the context's memory.
const DIALOGS: Id = Id(0x00fa_b51c_d1a1_0001);

/// The dialogs being drawn this frame, innermost last.
#[derive(Default)]
struct DialogStack {
    ids: Vec<Id>,
    /// For each dialog being drawn: whether one opened inside it this frame gave out focus (the
    /// innermost dialog, on top, keeps it).
    inner_focused: Vec<bool>,
    /// Every dialog shown this frame (open or not), by the id its title gives it, and which
    /// frame that is: two with one title in one UI are told apart by their order.
    shown: Vec<Id>,
    /// The open dialogs drawn this frame and last, in the order they began (one before those
    /// drawn in it).
    drawn: Vec<Id>,
    drawn_prev: Vec<Id>,
    frame: u64,
}

/// A dialog's own state between frames.
#[derive(Default, Clone)]
struct DialogState {
    was_open: bool,
    /// Where focus goes when it closes.
    return_focus: Option<Id>,
    /// Its size as last drawn (to center it).
    size: Vec2,
    /// The widget focused when it opens (`dialog_default`).
    default: Option<Id>,
    /// A dialog inside it closed with nowhere in it to give focus back to: it focuses its
    /// default or first widget again, after its content.
    refocus: bool,
    /// The modal dialog it was drawn in (None: none), modal again once it closes.
    modal_before: Option<Id>,
    /// The frame it was last shown in, open or not: one not shown last frame starts afresh.
    seen: u64,
    /// `Ui::close_dialog` was called in it this frame.
    close: bool,
    /// How tall its content was as last drawn: taller than the window has room for, it scrolls.
    content: f32,
    /// Frames in a row its size changed (drawn again for each, up to `SETTLE` of them).
    resizes: u8,
    /// It opened, focused its default again, or its own size changed last frame: scrolling, the
    /// widget focused in it is scrolled into view.
    moved: bool,
    /// Its content's height changed last frame: scrolling, the widget focused in it is kept in
    /// view when it was in view, never pulled back when scrolled out of it.
    grew: bool,
    /// Where its top left was placed last frame (None: not since it opened), kept while a new
    /// placement is less than a pixel from it (`placed`).
    placed: Option<Vec2>,
}

/// Where a dialog whose top left would be `centred` goes, on whole pixels of `ppp` per point,
/// staying at `last` (where it went last frame) while that's less than a pixel away. Its size is
/// measured from where it's placed, and it's placed by its size, so placed as it is it moved by
/// a ten-thousandth of a point and back every frame (2026-12-09: the Add Trigger dialog, its
/// fields' scrollbar showing every other frame).
fn placed(centred: Vec2, ppp: f32, last: Option<Vec2>) -> Vec2 {
    let ppp = if ppp.is_finite() && ppp > 0.0 { ppp } else { 1.0 };
    let snapped = vec2((centred.x * ppp).round() / ppp, (centred.y * ppp).round() / ppp);
    match last {
        Some(l) if (l.x - centred.x).abs() * ppp < 1.0 && (l.y - centred.y).abs() * ppp < 1.0 => l,
        _ => snapped,
    }
}

/// Frames in a row a dialog or menu whose size changed is drawn again for, placed by the size it
/// was just drawn at: enough for content filling the height to settle, and no more when sizes
/// keep changing.
pub(crate) const SETTLE: u8 = 8;

/// A popup drawn at `old` size last frame and at `new` this one, which changed `resizes` frames
/// in a row before: whether it's drawn again (placed by its new size), and the count to keep.
pub(crate) fn settle(old: Vec2, new: Vec2, resizes: u8) -> (bool, u8) {
    let changed = (old.x - new.x).abs() > 0.01 || (old.y - new.y).abs() > 0.01;
    if !changed {
        return (false, 0);
    }
    let n = resizes.saturating_add(1);
    (n <= SETTLE, n)
}

/// Whether a popup drawn scrolling or not (`scrolls`, decided by how tall its content was as last
/// drawn) should have done the other, its content now `content` tall: drawn again however many
/// frames its size has changed for (`settle`), as this changes once for content that stops
/// changing (2026-12-03: a dialog whose content first went past the window's bottom after
/// growing for more frames than `SETTLE` was left drawn past it, unscrolled).
pub(crate) fn scrolls_changed(content: f32, max_h: f32, scrolls: bool) -> bool {
    (content > max_h + 0.5) != scrolls
}

/// Runs `f` in `ui` (a popup's or a dialog's content) no taller than `max_h`: in a scroll area
/// that tall, keyed by `id`, when `scrolls` (it was taller as last drawn), else as it is, the
/// rest of `max_h` being the height left for content that fills it, either way. Returns what `f`
/// returned and how tall its content is. Widgets in it keep their ids either way, so focus and
/// state stay with them when it starts or stops scrolling. `fresh` (it's just opened): it starts
/// from its top, not where the wheel left it when it was open before (2026-12-03: a menu or
/// dialog closed while scrolled opened again scrolled there).
pub(crate) fn scroll_capped<R>(ui: &mut Ui, id: Id, max_h: f32, scrolls: bool, fresh: bool, f: impl FnOnce(&mut Ui) -> R) -> (R, f32) {
    // (In this `ui`, as the scroll area's id is made from its id)
    if fresh {
        forget_scroll(ui, id);
    }
    // `f` in a UI `max_h` tall from the cursor, with ids made from `child_id`. (Scrolling, from
    // its content's top, wherever it's scrolled to: content filling the height left measures as
    // it does when not scrolling, so it stops scrolling once that fits, 2026-12-03: it filled
    // the whole view below what's above it, and never fitted)
    let capped = |ui: &mut Ui, child_id: Id| {
        let at = ui.cursor();
        let rect = Rect::from_min_size(at, vec2(ui.available_width(), max_h.min(1e5)));
        let mut child = ui.child_ui_with_id(rect, Direction::Vertical, child_id);
        let r = f(&mut child);
        let h = (child.used_rect().max.y - at.y).max(0.0);
        ui.allocate(vec2(0.0, h));
        (r, h)
    };
    if scrolls {
        // (Its ids are the scroll area's content's: made from its own id, as when it doesn't scroll)
        ui.scroll_area(id, max_h, |ui| {
            let child_id = ui.id();
            capped(ui, child_id)
        })
    } else {
        forget_scroll(ui, id);
        // (The id the scroll area gives the UI it runs `f` in: its content's, made from its own id. 2026-12-07: it was
        // the next in this one, which the scroll area's content was until its ids became its own, so a popup or dialog
        // starting or stopping scrolling gave every widget in it another id, and focus was lost)
        let child_id = ui.make_id(("scroll", id)).with("content");
        capped(ui, child_id)
    }
}

/// Drops where the scroll area `id` in `ui` was scrolled to, for a popup or dialog drawn without
/// it (its content fits): when it scrolls again it starts from its top, as its content was just
/// drawn, not from where the wheel left it (2026-12-03: a dialog scrolling again after the window
/// grew and shrank back was drawn there, its focused widget out of view, and a key was lost).
pub(crate) fn forget_scroll(ui: &mut Ui, id: Id) {
    let area = ui.make_id(("scroll", id));
    ui.ctx.take_state::<super::containers::ScrollState>(area);
}

/// The open dialogs drawn this frame or last.
fn open_dialogs(ui: &mut Ui) -> Vec<Id> {
    let stack = ui.ctx.state::<DialogStack>(DIALOGS);
    stack.drawn.iter().chain(&stack.drawn_prev).copied().collect()
}

/// The innermost open dialog widget `f` is in (rule 4 and 5), if any.
fn focus_holder(ui: &mut Ui, f: Id) -> Option<Id> {
    let open = open_dialogs(ui);
    let m = &ui.ctx.memory;
    let holding: Vec<Id> = open.into_iter().filter(|d| m.in_scope(f, *d)).collect();
    // (The one drawn in all the others)
    holding.iter().copied().find(|d| holding.iter().all(|o| m.in_scope(*d, *o)))
}

/// The topmost dialog that took keys last frame (rule 1): the last begun in the modal dialog,
/// or of all when none was modal.
fn top_dialog(ui: &mut Ui) -> Option<Id> {
    let modal = ui.ctx.memory.modal_scope_prev;
    let prev = std::mem::take(&mut ui.ctx.state::<DialogStack>(DIALOGS).drawn_prev);
    let m = &ui.ctx.memory;
    let top = prev.iter().rev().find(|d| modal.is_none_or(|modal| m.in_scope(**d, modal))).copied();
    ui.ctx.state::<DialogStack>(DIALOGS).drawn_prev = prev;
    top
}

/// Dialog `id`, whose state is `st`, closing: focus given back by rule 4.
fn close_focus(ui: &mut Ui, id: Id, st: &DialogState) {
    for d in open_dialogs(ui) {
        let back = ui.ctx.state::<DialogState>(d).return_focus;
        if d != id && back.is_some_and(|b| ui.ctx.memory.in_scope(b, id)) {
            ui.ctx.state::<DialogState>(d).return_focus = st.return_focus;
        }
    }
    super::toast::dialog_closed(ui.ctx, id, st.return_focus);
    let focus = ui.ctx.memory.focus;
    if focus.is_some_and(|f| !ui.ctx.memory.in_scope(f, id)) {
        return;
    }
    let to = st.return_focus;
    ui.ctx.give_focus_back(to);
    // The dialog it's drawn in, or else the modal one it was drawn over while that's open
    let host = match ui.ctx.state::<DialogStack>(DIALOGS).ids.last() {
        Some(&outer) => Some(outer),
        None => st.modal_before.filter(|m| *m != id && ui.ctx.state::<DialogState>(*m).was_open),
    };
    if let Some(host) = host
        && !to.is_some_and(|t| ui.ctx.memory.in_scope(t, host))
    {
        ui.ctx.memory.set_focus(None);
        ui.ctx.state::<DialogState>(host).refocus = true;
    }
}

/// Dialog `id` closing: it, and any modal dialog drawn in it (no longer drawn either), stop
/// being modal this frame and last, the modal dialog it was drawn in (`before`) taking keys
/// again.
fn release_modal(ui: &mut Ui, id: Id, before: Option<Id>) {
    let m = &mut ui.ctx.memory;
    if m.modal_scope_prev.is_some_and(|s| m.in_scope(s, id)) {
        m.modal_scope_prev = before;
    }
    if m.modal_scope.is_some_and(|s| m.in_scope(s, id)) {
        m.modal_scope = before;
    }
}

/// A dialog's settings; `show` draws it. `Ui::dialog` is one with the defaults: modal, closed by
/// Escape and by its close button.
pub struct Dialog<'a> {
    title: &'a str,
    alert: bool,
    modal: bool,
    escape: bool,
    width: f32,
    description: Option<&'a str>,
}

impl<'a> Dialog<'a> {
    /// A modal dialog titled `title`, which Escape and its close button close.
    pub fn new(title: &'a str) -> Dialog<'a> {
        Dialog { title, alert: false, modal: true, escape: true, width: 380.0, description: None }
    }

    /// An alert dialog: one asking about something urgent (a screen reader reads it out at once).
    pub fn alert(mut self, on: bool) -> Self {
        self.alert = on;
        self
    }

    /// Modal (the default): the window behind is dimmed and takes neither the pointer nor Tab.
    /// Not modal: only the dialog's own area is kept from what's under it.
    pub fn modal(mut self, on: bool) -> Self {
        self.modal = on;
        self
    }

    /// Whether Escape and the close button close it (the default); off, only the app does.
    pub fn closable(mut self, on: bool) -> Self {
        self.escape = on;
        self
    }

    /// How wide it is, in points (narrower when the window is).
    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    /// What it says, for a screen reader to read with its title (an alert's message).
    pub fn description(mut self, text: &'a str) -> Self {
        self.description = Some(text);
        self
    }

    /// Draws the dialog while `*open`, centered over the window, with what `f` places in it.
    /// When it opens, its default widget (`Ui::dialog_default`), or else its first focusable
    /// one (its close button when nothing else is), takes focus; when it closes (Escape, its close button, or the app setting `*open`
    /// false, with this still called each frame), focus goes back to what had it. Returns what
    /// `f` returned, while open. Dialogs are told apart by their titles: two with one title in
    /// one UI, by their order, so give each its own id with `push_id` when which of them are
    /// shown changes from frame to frame.
    pub fn show<R>(self, ui: &mut Ui, open: &mut bool, f: impl FnOnce(&mut Ui) -> R) -> Option<R> {
        let id = dialog_id(ui, ui.make_id(("dialog", self.title)));
        let frame = ui.ctx.memory.frame;
        let mut st = ui.ctx.state::<DialogState>(id).clone();
        // (Not shown last frame: whatever it knew is stale, its focus to give back included)
        if st.seen + 1 < frame {
            st.was_open = false;
        }
        st.seen = frame;
        if !*open {
            if st.was_open {
                // Closed by the app: what it gave the keys and Tab to takes them back at once,
                // not a frame later (keys typed meanwhile would be lost)
                close_focus(ui, id, &st);
                release_modal(ui, id, st.modal_before);
                ui.ctx.output.needs_repaint = true;
                st.was_open = false;
            }
            *ui.ctx.state::<DialogState>(id) = st;
            return None;
        }
        let opening = !st.was_open;
        // (The modal scope before this one: back to it when this one closes)
        let modal_before = ui.ctx.memory.modal_scope;
        if opening {
            // (A menu, dropdown or colour picker open closes first: focus goes back to where it
            // was before the menu, or to the field the dropdown or picker opened from)
            super::menu::close_for_dialog(ui.ctx, self.modal);
            super::popup::close_popup_for_dialog(ui.ctx, self.modal);
            st = DialogState { was_open: true, return_focus: ui.ctx.memory.focus, size: st.size, content: st.content, seen: frame, ..Default::default() };
        }
        st.modal_before = modal_before;
        st.close = false;
        *ui.ctx.state::<DialogState>(id) = st.clone();
        let theme = ui.theme().clone();
        let screen = ui.ctx.window_rect().unwrap_or_else(|| ui.max_rect());
        let w = self.width.min(screen.width() - 32.0).max(120.0);
        let pos = placed((screen.center() - vec2(w, st.size.y) * 0.5).max(screen.min + vec2(16.0, 16.0)), ui.ctx.pixels_per_point(), st.placed);
        let pad = theme.group_padding * 1.5;
        // Its content takes no more than the window has room for below its title bar; taller,
        // it scrolls, so the widgets past the window's bottom can be scrolled to (2026-12-03)
        let max_h = (screen.height() - 32.0 - (theme.row_height + pad) - pad * 2.0).max(theme.row_height);
        let scrolls = st.content > max_h + 0.5;
        // Scrolling, the widget focused in it is kept in view as it opens (focused last frame),
        // and as its size or the window's changes: one that would be out of view takes no keys
        // (2026-12-03: its default button opened past the view's bottom, and Enter did nothing).
        // As only its content's height changes, only when it was in view as last drawn: one
        // scrolled out of view on purpose stays there (2026-12-03: a growing log pulled the
        // view back to its focused button every frame)
        let m = &ui.ctx.memory;
        let in_sight = m.focus.is_some() && m.focus_in_sight == m.focus;
        if scrolls && (st.moved || (st.grew && in_sight)) && m.focus.is_some_and(|f| m.in_scope(f, id)) {
            ui.ctx.memory.reveal_focus = true;
        }
        // (Its scrollbar goes in the padding at its right, so the content is as wide either way)
        let bar_w = if scrolls { (theme.scrollbar_width + 2.0).min(pad) } else { 0.0 };
        let area = if self.modal { screen } else { Rect::from_min_size(pos, vec2(w, st.size.y.max(1.0))) };
        let escape = self.escape;
        let mut closed = false;
        let stack = ui.ctx.state::<DialogStack>(DIALOGS);
        stack.ids.push(id);
        stack.inner_focused.push(false);
        stack.drawn.push(id);
        let (r, frame) = ui.popup_area(id, area, true, |ui| {
            if self.modal {
                ui.ctx.painter.rect(LayerId::Popup, Rect::EVERYTHING, screen, theme.modal_backdrop, 0.0);
            }
            // (What's drawn from here on is its box, which grows as it opens; the backdrop only fades)
            let boxed = ui.ctx.painter.target_len(LayerId::Popup);
            let accessed = ui.ctx.access.len();
            let bg = ui.ctx.painter.placeholder(LayerId::Popup, Rect::EVERYTHING);
            let role = if self.alert { Role::AlertDialog } else { Role::Dialog };
            let node = ui.access_node(id, Rect::from_min_size(pos, vec2(w, st.size.y)), role, self.title);
            node.modal = self.modal;
            node.description = self.description.map(str::to_string);
            // Its title bar, with a close button at its right
            let bar = Rect::from_min_size(pos, vec2(w, theme.row_height + pad));
            ui.ctx.painter.rect(LayerId::Popup, Rect::EVERYTHING, bar, theme.header_bg, theme.radius);
            // (A title wider than its bar ends with "…" before the close button: it ran on over the button and
            // past the dialog. A screen reader reads all of it)
            let room = w - pad * 2.0 - if self.escape { theme.row_height + pad * 0.5 } else { 0.0 };
            let (g, cut) = ui.layout_text_fitted(self.title, theme.heading_size, room);
            let title_at = vec2(pos.x + pad, bar.center().y - g.size.y * 0.5);
            ui.ctx.painter.text(LayerId::Popup, Rect::EVERYTHING, title_at, &g, theme.strong_text);
            let title_id = id.with("title");
            ui.with_access_parent(id, |ui| {
                ui.access_node(title_id, Rect::from_min_size(title_at, g.size), Role::Heading, self.title).level = Some(2);
            });
            // (Cut short, its whole text is its tooltip)
            if cut {
                let tr = ui.interact(Rect::from_min_size(title_at, g.size), title_id, Sense::HOVER);
                ui.tooltip(&tr, self.title);
            }
            let r = ui.with_access_parent(id, |ui| {
                ui.focus_scope(id, |ui| {
                    if self.modal {
                        ui.set_modal_scope(id);
                    }
                    let inner = Rect::from_min_max(vec2(pos.x + pad, bar.max.y + pad), vec2(pos.x + w - pad + bar_w, bar.max.y + 1e5));
                    let mut child = ui.child_ui(inner, Direction::Vertical);
                    let (r, content) = scroll_capped(&mut child, id.with("content"), max_h, scrolls, opening, f);
                    let used = child.used_rect();
                    // (After its content, so Tab reaches it last)
                    if escape {
                        let s = theme.row_height;
                        let close = Rect::from_min_size(vec2(bar.max.x - s - pad * 0.5, bar.center().y - s * 0.5), vec2(s, s));
                        let cr = ui.interact(close, id.with("close"), Sense::CLICK);
                        let v = ui.visuals_for(&theme.button, &cr);
                        if cr.hovered {
                            ui.paint_rect(close, v.bg, theme.radius);
                            ui.set_cursor_icon(CursorIcon::PointingHand);
                        }
                        let x = ui.layout_text("\u{d7}", theme.heading_size, None);
                        ui.paint_galley(close.center() - x.size * 0.5, &x, v.text);
                        ui.access(&cr, Role::Button, "Close");
                        closed |= cr.clicked;
                    }
                    ((r, content), used.max.y.max(bar.max.y))
                })
            });
            let (r, bottom) = r;
            let frame = Rect::from_min_max(pos, vec2(pos.x + w, bottom + pad));
            ui.ctx.painter.fill_placeholder(LayerId::Popup, bg, frame, theme.popup_bg, theme.radius);
            ui.ctx.painter.rect_stroke(LayerId::Popup, Rect::EVERYTHING, frame, theme.separator, theme.radius, 1.0);
            // Placed by the height it had last frame, unknown as it opens: moved to where the
            // height it has now centres it, before it's seen, so it's centred from its first
            // frame (its widgets are found where they are from the next, drawn at once)
            let centred = placed((screen.center() - vec2(w, frame.height()) * 0.5).max(screen.min + vec2(16.0, 16.0)), ui.ctx.pixels_per_point(), Some(pos));
            let shift = centred - pos;
            if shift != Vec2::ZERO {
                ui.ctx.painter.transform_target_since(LayerId::Popup, boxed, frame.center(), 1.0, 1.0, shift);
                // (And its widgets are where a screen reader and a test find them, there too)
                ui.ctx.access.shift_since(accessed, shift);
            }
            let frame = Rect::from_min_size(frame.min + shift, frame.size());
            ui.set_access_rect(id, frame);
            // It grows from the window's middle as it opens, and shrinks back there as it closes
            ui.area_motion_from(super::Motion::grow(frame.center()), boxed);
            ((r, frame), if self.modal { screen } else { frame })
        });
        let stack = ui.ctx.state::<DialogStack>(DIALOGS);
        stack.ids.pop();
        let inner_focused = stack.inner_focused.pop().unwrap_or(false);
        let mut st = ui.ctx.state::<DialogState>(id).clone();
        let (r, content) = r;
        st.moved = opening || (st.size - frame.size()).length() > 0.5;
        st.grew = (st.content - content).abs() > 0.5;
        st.content = content;
        // Placed by the size it had last frame: drawn again at once when that changed (opened,
        // or its content grew or shrank), centred by the size it has now, not a frame late
        let (again, resizes) = settle(st.size, frame.size(), st.resizes);
        st.resizes = resizes;
        ui.ctx.output.needs_repaint |= again || scrolls_changed(content, max_h, scrolls);
        ui.ctx.output.settling |= again;
        st.size = frame.size();
        st.placed = Some(frame.min);
        closed |= std::mem::take(&mut st.close);
        // Escape, when it holds focus, or nothing has focus and it's on top (rule 5). (After its
        // content, so a menu open in it takes Escape first; in its own scope, as a modal dialog
        // open over it keeps Escape from it)
        if escape && !closed {
            // (Focus as the frame began, when a field it was in gave it up on Escape)
            let m = &ui.ctx.memory;
            let holds = match m.focus.or(m.focus_start) {
                Some(f) => focus_holder(ui, f) == Some(id),
                None => top_dialog(ui) == Some(id),
            };
            if holds && ui.focus_scope(id, |ui| ui.consume_key(Key::Escape)) {
                closed = true;
            }
        }
        // Behind the modal dialog (rule 1): one drawn before it that's outside it, or, for a
        // non-modal one, drawn after it outside it
        let behind = {
            let m = &ui.ctx.memory;
            let apart = |o: Id| !m.in_scope(o, id) && !m.in_scope(id, o);
            let before = m.modal_scope.is_some_and(apart);
            let after = m.modal_scope_prev.filter(|o| apart(*o));
            before || after.is_some_and(|o| !ui.ctx.state::<DialogStack>(DIALOGS).drawn.contains(&o) && ui.ctx.state::<DialogState>(o).was_open)
        };
        // (Whether it set focus, which a dialog it's in, opening this frame too, leaves be)
        let mut took_focus = false;
        if closed {
            *open = false;
            st.was_open = false;
            close_focus(ui, id, &st);
            ui.ctx.memory.focus_claimed = true;
            // Closed: no longer modal this frame, so the focus it gives back isn't dropped as
            // behind it, and what's drawn after it takes keys at once
            release_modal(ui, id, modal_before);
            ui.ctx.output.needs_repaint = true;
        } else if (opening || st.refocus) && !inner_focused && !behind {
            // Its default widget, or its first in the Tab order: its content's first, or its
            // close button (placed last) when its content has none
            let first = ui.ctx.memory.focus_order.iter().find(|(w, s)| *s == Some(id) && !ui.ctx.memory.hidden_stops.contains(w)).map(|(w, _)| *w);
            match st.default.or(first) {
                // (Scrolled into view next frame, when it scrolls: `moved`)
                Some(f) => {
                    ui.ctx.request_focus(f);
                    st.moved = true;
                }
                // Nothing in it takes focus: none is left behind a modal one
                None if self.modal => ui.ctx.memory.set_focus(None),
                // (A non-modal one with nothing to focus leaves focus to the dialog it's in)
                None => {}
            }
            took_focus = st.default.or(first).is_some() || self.modal;
        }
        // A dialog it's in, opening this frame too, leaves focus where this one put it
        if took_focus || inner_focused {
            let stack = ui.ctx.state::<DialogStack>(DIALOGS);
            if let Some(outer) = stack.inner_focused.last_mut() {
                *outer = true;
            }
        }
        st.refocus = false;
        *ui.ctx.state::<DialogState>(id) = st;
        Some(r)
    }
}

/// Dialog `id`'s id this frame: the same id shown again in one frame (two dialogs with one title
/// in one UI) is told apart by its order, so the two don't share their state. (`push_id` gives
/// each an id of its own that doesn't depend on the order.)
fn dialog_id(ui: &mut Ui, id: Id) -> Id {
    let frame = ui.ctx.memory.frame;
    let stack = ui.ctx.state::<DialogStack>(DIALOGS);
    if stack.frame != frame {
        stack.drawn_prev = if stack.frame + 1 == frame { std::mem::take(&mut stack.drawn) } else { Vec::new() };
        stack.drawn.clear();
        stack.frame = frame;
        stack.shown.clear();
    }
    let before = stack.shown.iter().filter(|s| **s == id).count();
    stack.shown.push(id);
    if before == 0 { id } else { id.with(("again", before)) }
}

impl Ui<'_> {
    /// Closes the dialog this is drawn in once its content is drawn, as its close button does
    /// (focus given back, and what's behind it taking keys again, this same frame): a button
    /// that answers it. Setting its `open` false after `show` closes it too, a frame later.
    pub fn close_dialog(&mut self) {
        if let Some(&d) = self.ctx.state::<DialogStack>(DIALOGS).ids.last() {
            self.ctx.state::<DialogState>(d).close = true;
        }
    }

    /// A modal dialog titled `title` while `*open` (see `Dialog` for more settings): Escape and
    /// its close button close it.
    pub fn dialog<R>(&mut self, open: &mut bool, title: &str, f: impl FnOnce(&mut Ui) -> R) -> Option<R> {
        Dialog::new(title).show(self, open, f)
    }

    /// Makes `response`'s widget the one focused when the dialog it's in opens (its safest
    /// button, say), in place of its first.
    pub fn dialog_default(&mut self, response: &Response) {
        if let Some(&d) = self.ctx.state::<DialogStack>(DIALOGS).ids.last() {
            self.ctx.state::<DialogState>(d).default = Some(response.id);
        }
    }

    /// A modal alert dialog asking `message`, with a button to go ahead (`confirm`, focused when
    /// it opens) and one not to (`cancel`). Returns Some(true) the frame `confirm` is chosen,
    /// Some(false) when it's cancelled (its button, Escape or the close button), closing it
    /// either way.
    pub fn confirm_dialog(&mut self, open: &mut bool, title: &str, message: &str, confirm: &str, cancel: &str) -> Option<bool> {
        let was_open = *open;
        let mut answer = None;
        Dialog::new(title).alert(true).description(message).show(self, open, |ui| {
            ui.wrapped_label(message);
            ui.add_space(4.0);
            // Cancel at the left edge, the action going ahead at the right (2026-12-05, Erik: a
            // panel's primary action is always at its right)
            let pad = ui.theme().button_padding.x;
            let size = ui.theme().text_size;
            let yes_w = ui.layout_text(confirm, size, None).size.x + pad * 2.0;
            let gap = ui.theme().item_spacing.x;
            let no_w = ui.layout_text(cancel, size, None).size.x + pad * 2.0;
            // (Too narrow for both on one row, the action goes on a row of its own below, still at
            // the right)
            let one_row = no_w + gap + yes_w <= ui.available_width();
            let mut yes = |ui: &mut Ui| {
                ui.add_space((ui.available_width() - yes_w).max(0.0));
                let yes = ui.button(confirm);
                ui.dialog_default(&yes);
                if yes.clicked() {
                    answer = Some(true);
                }
            };
            let no = ui.horizontal(|ui| {
                let no = ui.button(cancel).clicked();
                if one_row {
                    yes(ui);
                }
                no
            });
            if !one_row {
                ui.horizontal(&mut yes);
            }
            if no {
                answer = Some(false);
            }
            if answer.is_some() {
                ui.close_dialog();
            }
        });
        if was_open && !*open && answer.is_none() {
            answer = Some(false);
        }
        answer
    }
}

#[cfg(test)]
mod tests {
    use crate::access::Role;
    use crate::harness::Harness;
    use crate::input::{Key, Modifiers};
    use crate::ui::Ui;

    #[derive(Default)]
    struct App {
        open: bool,
        saved: bool,
        name: String,
        answer: Option<bool>,
        confirm: bool,
        outside: u32,
    }

    fn app(ui: &mut Ui, s: &mut App) {
        if ui.button("Rename").clicked() {
            s.open = true;
        }
        if ui.button("Behind").clicked() {
            s.outside += 1;
        }
        if ui.button("Delete").clicked() {
            s.confirm = true;
        }
        ui.dialog(&mut s.open, "Rename file", |ui| {
            ui.text_edit(&mut s.name, "Name");
            if ui.button("Save").clicked() {
                s.saved = true;
            }
        });
        // (Closed by the app)
        if s.saved {
            s.open = false;
            s.saved = false;
        }
        if let Some(a) = ui.confirm_dialog(&mut s.confirm, "Delete file?", "It goes to the trash.", "Delete", "Keep") {
            s.answer = Some(a);
        }
    }

    fn focused<S>(h: &Harness<S>) -> String {
        h.focused().map(|n| n.label).unwrap_or_default()
    }

    #[test]
    fn a_dialog_focuses_its_first_field_keeps_tab_in_it_and_gives_focus_back() {
        let mut h = Harness::new_state(app, App::default());
        h.press(Key::Tab);
        h.press(Key::Enter);
        let d = h.get(Role::Dialog, "Rename file");
        assert!(d.modal);
        assert_eq!(focused(&h), "Name", "its first field");
        h.type_text("notes.md");
        assert_eq!(h.state().name, "notes.md");
        // Tab goes round its own widgets: the field, Save and its close button
        let mut seen = Vec::new();
        for _ in 0..4 {
            h.press(Key::Tab);
            seen.push(focused(&h));
        }
        assert_eq!(seen, ["Save", "Close", "Name", "Save"]);
        h.press(Key::Escape);
        assert!(h.query(Role::Dialog, "Rename file").is_none());
        assert_eq!(focused(&h), "Rename", "focus is back");
    }

    /// A dialog whose content grows (a list arriving) is placed again by its new size: a click
    /// on what's under the new rows lands where it settled, as a window draws it again before a
    /// person can point (2026-12-09: the harness clicked where the frame before had it, a frame
    /// out of place, and missed).
    #[test]
    fn a_click_in_a_dialog_whose_content_grew_lands_where_it_settled() {
        #[derive(Default)]
        struct Growing {
            open: bool,
            rows: usize,
            pressed: u32,
        }
        let mut h = Harness::new_state(
            |ui: &mut Ui, s: &mut Growing| {
                super::Dialog::new("Choose").show(ui, &mut s.open, |ui| {
                    for i in 0..s.rows {
                        ui.label(&format!("Row {i}"));
                    }
                    if ui.button("Last").clicked() {
                        s.pressed += 1;
                    }
                });
            },
            Growing { open: true, ..Default::default() },
        );
        h.steps(3);
        h.state_mut().rows = 12;
        assert!(h.step().settling, "placed again by its new size");
        h.click(Role::Button, "Last");
        assert_eq!(h.state().pressed, 1);
    }

    /// A dialog is centred over the window from the first frame it's drawn, though it's placed
    /// before its height is known.
    #[test]
    fn a_dialog_is_centred_from_its_first_frame() {
        let mut h = Harness::new_state(app, App::default());
        h.step();
        h.state_mut().open = true;
        h.step();
        let window = h.ctx().window_rect().expect("the window");
        let d = h.get(Role::Dialog, "Rename file").rect;
        assert!(d.height() > 20.0, "drawn with its content");
        assert!((d.center().y - window.center().y).abs() < 1.0, "{d:?} in {window:?}");
        assert!((d.center().x - window.center().x).abs() < 1.0, "{d:?} in {window:?}");
    }

    #[test]
    fn a_modal_dialog_keeps_the_pointer_from_what_is_behind_it() {
        let mut h = Harness::new_state(app, App::default());
        let behind = h.get(Role::Button, "Behind").rect.center();
        h.click(Role::Button, "Rename");
        h.click_at(behind);
        assert_eq!(h.state().outside, 0);
        h.click(Role::Button, "Close");
        assert!(!h.state().open);
        h.click_at(behind);
        assert_eq!(h.state().outside, 1);
    }

    #[test]
    fn the_app_closing_a_dialog_gives_focus_back_too() {
        let mut h = Harness::new_state(app, App::default());
        h.press(Key::Tab);
        h.press(Key::Enter);
        h.click(Role::Button, "Save");
        h.step();
        assert!(h.query(Role::Dialog, "Rename file").is_none());
        assert_eq!(focused(&h), "Rename");
    }

    #[test]
    fn a_confirm_dialogs_cancel_is_at_its_left_and_its_action_at_its_right() {
        let mut h = Harness::new_state(app, App::default());
        h.state_mut().confirm = true;
        h.step();
        let d = h.get(Role::AlertDialog, "Delete file?").rect;
        let keep = h.get(Role::Button, "Keep").rect;
        let delete = h.all(Role::Button).into_iter().filter(|n| n.label == "Delete").map(|n| n.rect).find(|r| d.contains(r.center())).expect("its Delete");
        // (Its content inset by its padding on both sides)
        let pad = keep.min.x - d.min.x;
        assert!(pad > 0.0 && pad < d.width() / 4.0, "Keep at its left: {keep:?} in {d:?}");
        assert!((d.max.x - delete.max.x - pad).abs() < 0.5, "Delete at its right: {delete:?} in {d:?}");
        assert!((keep.center().y - delete.center().y).abs() < 0.5, "on one row");
    }

    #[test]
    fn a_confirm_dialog_answers_yes_or_no() {
        let mut h = Harness::new_state(app, App::default());
        h.focus(Role::Button, "Delete");
        h.press(Key::Enter);
        let d = h.get(Role::AlertDialog, "Delete file?");
        assert_eq!(d.description.as_deref(), Some("It goes to the trash."));
        assert_eq!(focused(&h), "Delete", "its confirm button");
        // (Its own Delete button is in the dialog, over the one that opened it)
        h.press(Key::Enter);
        assert_eq!(h.state().answer, Some(true));
        assert!(h.query(Role::AlertDialog, "Delete file?").is_none());
        h.step();
        assert_eq!(focused(&h), "Delete");
        h.press(Key::Enter);
        h.click(Role::Button, "Keep");
        assert_eq!(h.state().answer, Some(false));
        h.press(Key::Enter);
        h.state_mut().answer = None;
        h.press(Key::Escape);
        assert_eq!(h.state().answer, Some(false), "Escape is no");
    }

    #[test]
    fn a_dialog_with_nothing_focusable_focuses_its_close_button_and_leaves_none_behind() {
        #[derive(Default)]
        struct S {
            open: bool,
            fixed: bool,
            opened: u32,
        }
        let mut h = Harness::new_state(
            |ui, s: &mut S| {
                if ui.button("Open").clicked() {
                    s.opened += 1;
                    s.open = true;
                }
                ui.dialog(&mut s.open, "About", |ui| ui.label("Version 2.3.0"));
                crate::widgets::dialog::Dialog::new("Busy").closable(false).show(ui, &mut s.fixed, |ui| ui.label("Working"));
            },
            S::default(),
        );
        h.press(Key::Tab);
        h.press(Key::Enter);
        assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("Close"));
        h.press(Key::Enter);
        assert!(h.query(Role::Dialog, "About").is_none(), "Enter closes it");
        assert_eq!(h.state().opened, 1, "and doesn't press what opened it");
        // One that can't be closed: nothing has focus, and Enter reaches nothing behind it
        h.state_mut().fixed = true;
        h.steps(2);
        assert!(h.focused().is_none());
        let open = h.ctx().memory.focus_order.iter().map(|(id, _)| *id).next().unwrap();
        h.ctx().request_focus(open);
        h.press(Key::Enter).press(Key::Space);
        assert_eq!(h.state().opened, 1, "a button behind a modal dialog takes no keys");
    }

    #[derive(Default)]
    struct Nested {
        outer: bool,
        inner: bool,
        outer_name: String,
        inner_name: String,
        behind: String,
        grab: bool,
    }

    fn nested(ui: &mut Ui, s: &mut Nested) {
        let behind = ui.text_edit(&mut s.behind, "Behind");
        if s.grab {
            // (The app focusing a field behind the open dialog)
            ui.ctx().request_focus(behind.id);
            s.grab = false;
        }
        if ui.button("Open both").clicked() {
            s.outer = true;
            s.inner = true;
        }
        let Nested { outer, inner, outer_name, inner_name, .. } = s;
        ui.dialog(outer, "Outer", |ui| {
            ui.text_edit(outer_name, "Outer name");
            ui.dialog(inner, "Inner", |ui| {
                ui.text_edit(inner_name, "Inner name");
            });
        });
    }

    #[test]
    fn dialogs_opened_together_focus_the_one_on_top() {
        let mut h = Harness::new_state(nested, Nested::default());
        h.click(Role::Button, "Open both");
        h.step();
        assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("Inner name"));
        h.type_text("x");
        assert_eq!((h.state().outer_name.as_str(), h.state().inner_name.as_str()), ("", "x"), "typing reaches the dialog on top only");
    }

    #[test]
    fn focus_given_to_a_field_behind_an_open_modal_dialog_is_dropped() {
        let mut h = Harness::new_state(nested, Nested::default());
        h.focus(Role::Button, "Open both");
        h.press(Key::Enter);
        h.step();
        h.state_mut().grab = true;
        h.step();
        assert!(h.focused().is_none(), "nothing behind the dialog keeps focus");
        h.type_text("x");
        assert_eq!(h.state().behind, "", "the field behind takes no keys");
        // Closed, focus given back outside it is kept
        h.press(Key::Escape).press(Key::Escape);
        assert!(h.query(Role::Dialog, "Outer").is_none());
        assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("Open both"), "focus is back where it was");
    }

    #[test]
    fn closing_the_inner_of_dialogs_opened_together_focuses_the_outer_one() {
        let mut h = Harness::new_state(nested, Nested::default());
        h.click(Role::Button, "Open both");
        h.step();
        assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("Inner name"));
        let inner = h.get(Role::Dialog, "Inner").id;
        let close = h.tree().descendants(inner).into_iter().find(|n| n.role == Role::Button && n.label == "Close").unwrap().rect.center();
        h.click_at(close);
        assert!(h.query(Role::Dialog, "Inner").is_none());
        h.get(Role::Dialog, "Outer");
        // Not the button behind it that opened both, which the outer dialog keeps from keys
        assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("Outer name"));
        h.type_text("y");
        assert_eq!(h.state().outer_name, "y");
        // The app closing the inner one does the same
        h.state_mut().inner = true;
        h.steps(2);
        assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("Inner name"));
        h.state_mut().inner = false;
        h.step();
        assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("Outer name"), "the field it was opened from");
    }

    /// One frame with `key` pressed (and `text` typed), and nothing after it: as an
    /// event-driven host draws only on input.
    fn key_frame<S>(h: &mut Harness<S>, key: Key, text: &str) -> bool {
        let mut events = vec![crate::input::InputEvent::Key(key)];
        if !text.is_empty() {
            events.push(crate::input::InputEvent::Text(text.into()));
        }
        h.run(crate::input::UiInput { events, ..Default::default() }).needs_repaint
    }

    #[derive(Default)]
    struct Closing {
        open: bool,
        name: String,
        confirm: bool,
        answer: Option<bool>,
    }

    /// A field behind dialogs: one the app closes from its OK button, and a confirm dialog.
    fn closing(field_first: bool) -> impl FnMut(&mut Ui, &mut Closing) {
        move |ui: &mut Ui, s: &mut Closing| {
            if field_first {
                ui.text_edit(&mut s.name, "Name");
            }
            let mut close = false;
            ui.dialog(&mut s.open, "Ask", |ui| {
                if ui.button("OK").clicked() {
                    close = true;
                }
            });
            if close {
                s.open = false;
            }
            if let Some(a) = ui.confirm_dialog(&mut s.confirm, "Sure?", "Really.", "Yes", "No") {
                s.answer = Some(a);
            }
            if !field_first {
                ui.text_edit(&mut s.name, "Name");
            }
        }
    }

    #[test]
    fn keys_reach_the_field_behind_at_once_when_the_app_closes_a_dialog() {
        for field_first in [false, true] {
            let mut h = Harness::new_state(closing(field_first), Closing::default());
            h.focus(Role::TextInput, "Name");
            h.state_mut().open = true;
            h.steps(2);
            assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("OK"));
            let again = key_frame(&mut h, Key::Enter, "");
            assert!(!h.state().open);
            // The frame the app closed it in asks for another, so the next key comes after the
            // dialog knows it's closed
            assert!(again, "field first: {field_first}");
            if field_first {
                h.step();
            }
            key_frame(&mut h, Key::B, "b");
            key_frame(&mut h, Key::C, "c");
            assert_eq!(h.state().name, "bc", "no key lost (field first: {field_first})");
        }
    }

    #[test]
    fn a_confirm_dialog_answered_gives_the_keys_back_in_the_same_frame() {
        for field_first in [false, true] {
            let mut h = Harness::new_state(closing(field_first), Closing::default());
            h.focus(Role::TextInput, "Name");
            h.state_mut().confirm = true;
            h.steps(2);
            assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("Yes"));
            key_frame(&mut h, Key::Enter, "");
            assert_eq!(h.state().answer, Some(true));
            assert!(!h.state().confirm);
            assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("Name"), "focus back at once");
            key_frame(&mut h, Key::X, "x");
            assert_eq!(h.state().name, "x", "field first: {field_first}");
        }
        // Escape and a key typed in one frame (between two frames drawn): the key reaches the
        // field after the dialog Escape closed. (The context gives a frame one key, holding the
        // rest for the next: taking them all, the dialog does this itself)
        let mut h = Harness::new_state(closing(false), Closing::default());
        h.focus(Role::TextInput, "Name");
        h.state_mut().confirm = true;
        h.steps(2);
        h.ctx().whole_input = true;
        let events = vec![crate::input::InputEvent::Key(Key::Escape), crate::input::InputEvent::Key(Key::Y), crate::input::InputEvent::Text("y".into())];
        h.run(crate::input::UiInput { events, ..Default::default() });
        assert_eq!(h.state().answer, Some(false));
        assert_eq!(h.state().name, "y");
    }

    #[derive(Default)]
    struct Two {
        a: bool,
        b: bool,
        x: String,
        y: String,
    }

    /// A title wider than the dialog ends with "…" before its close button (it ran on over the button and past
    /// the dialog); a screen reader reads all of it.
    #[test]
    fn a_title_wider_than_its_dialog_stops_before_the_close_button() {
        const LONG: &str = "Delete 3b8e5d21-7c4f-4a90-b6e2-9d1f0a5c8e47.md from the pages of this project for good?";
        let mut h = Harness::new_state(
            |ui, open: &mut bool| {
                ui.dialog(open, LONG, |ui| ui.label("It can't be brought back."));
            },
            true,
        );
        h.steps(3);
        let dialog = h.get(Role::Dialog, LONG).rect;
        let title = h.get(Role::Heading, LONG).rect;
        let close = h.get(Role::Button, "Close").rect;
        assert!(title.width() > 100.0, "as much of it as fits: {title:?}");
        assert!(title.max.x <= close.min.x + 0.5, "{title:?} runs under the close button at {close:?}");
        assert!(title.max.x <= dialog.max.x, "{title:?} runs past the dialog {dialog:?}");
        assert_eq!(h.get(Role::Heading, LONG).description.as_deref(), Some(LONG), "its whole text as its tooltip");
    }

    #[test]
    fn dialogs_with_one_title_keep_their_own_state() {
        let mut h = Harness::new_state(
            |ui: &mut Ui, s: &mut Two| {
                let Two { a, b, x, y } = s;
                ui.dialog(a, "Edit", |ui| {
                    ui.text_edit(x, "First");
                    ui.text_edit(y, "Second");
                });
                ui.dialog(b, "Edit", |ui| ui.label("other"));
            },
            Two::default(),
        );
        h.state_mut().a = true;
        h.steps(2);
        assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("First"));
        h.press(Key::Tab);
        h.step();
        assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("Second"), "not pulled back each frame");
        h.type_text("z");
        assert_eq!(h.state().y, "z");
        // The other opened over it, and closed: focus back in the first
        h.state_mut().b = true;
        h.steps(2);
        h.press(Key::Escape);
        assert!(!h.state().b && h.state().a);
        assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("Second"));
    }

    #[derive(Default)]
    struct Guarded {
        open: bool,
        opened: u32,
    }

    #[test]
    fn a_dialog_the_app_stops_drawing_opens_afresh_next_time() {
        let mut h = Harness::new_state(
            |ui: &mut Ui, s: &mut Guarded| {
                if ui.button("Open").clicked() {
                    s.open = true;
                    s.opened += 1;
                }
                // (Drawn only while open)
                if s.open {
                    let mut done = false;
                    ui.dialog(&mut s.open, "Guarded", |ui| {
                        if ui.button("Done").clicked() {
                            done = true;
                        }
                    });
                    if done {
                        s.open = false;
                    }
                }
            },
            Guarded::default(),
        );
        for round in 1..=2 {
            h.focus(Role::Button, "Open");
            h.press(Key::Enter);
            h.step();
            assert_eq!(h.state().opened, round);
            assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("Done"), "round {round}");
            h.press(Key::Enter);
            assert!(!h.state().open);
            h.steps(3);
        }
    }

    /// Two dialogs, "First" and "Second" (drawn in First's content when nested, after it when
    /// not), each with a field (Second, when bare, with only a label and no close button), over
    /// a field "Main".
    #[derive(Default)]
    struct Mixed {
        first_modal: bool,
        second_modal: bool,
        nested: bool,
        bare: bool,
        first: bool,
        second: bool,
        main: String,
        a: String,
        b: String,
    }

    fn mixed(ui: &mut Ui, s: &mut Mixed) {
        ui.text_edit(&mut s.main, "Main");
        let Mixed { first_modal, second_modal, nested, bare, first, second, a, b, .. } = s;
        let mut second_dialog = |ui: &mut Ui| {
            super::Dialog::new("Second").modal(*second_modal).closable(!*bare).width(200.0).show(ui, second, |ui| {
                if *bare {
                    ui.label("Working");
                } else {
                    ui.text_edit(b, "Second field");
                }
            });
        };
        super::Dialog::new("First").modal(*first_modal).show(ui, first, |ui| {
            ui.text_edit(a, "First field");
            if *nested {
                second_dialog(ui);
            }
        });
        if !*nested {
            second_dialog(ui);
        }
    }

    #[derive(Clone, Copy, Debug)]
    enum Do {
        /// The app opens First, Second, or both in one frame.
        Open(bool, bool),
        /// The app closes First, Second, or both in one frame.
        Close(bool, bool),
        Escape,
        /// Focus given to Main (as a screen reader gives it).
        FocusMain,
    }

    #[test]
    fn dialogs_in_any_mix_give_focus_by_the_rules() {
        use Do::*;
        const BOTH: Do = Open(true, true);
        // (first modal, second modal, nested, steps each with what's focused after it and
        // whether First and Second are open)
        type Row = (bool, bool, bool, &'static [(Do, &'static str, bool, bool)]);
        let mut rows: Vec<Row> = Vec::new();
        for (fm, sm) in [(false, false), (false, true), (true, false), (true, true)] {
            // A non-modal Second drawn after a modal First, outside it, is behind it
            let behind = fm && !sm;
            let (on_top, after_first_esc): (&str, (&str, bool, bool)) = if behind { ("First field", ("Main", false, true)) } else { ("Second field", ("First field", true, false)) };
            let leak = |v: Vec<(Do, &'static str, bool, bool)>| -> &'static [(Do, &'static str, bool, bool)] { Vec::leak(v) };
            // Siblings: the app closes the one underneath, then the other
            rows.push((fm, sm, false, leak(vec![(Open(true, false), "First field", true, false), (Open(false, true), on_top, true, true), (Close(true, false), if behind { "Main" } else { "Second field" }, false, true), (Close(false, true), "Main", false, false)])));
            // Siblings: the one on top closes first
            rows.push((fm, sm, false, leak(vec![(Open(true, false), "First field", true, false), (Open(false, true), on_top, true, true), (Close(false, true), "First field", true, false), (Close(true, false), "Main", false, false)])));
            // Siblings: Escape closes the one holding focus (Main, a field outside both, ends its
            // edit on Escape, and neither closes)
            let second_esc = if behind { ("", false, true) } else { ("Main", false, false) };
            rows.push((fm, sm, false, leak(vec![(Open(true, false), "First field", true, false), (Open(false, true), on_top, true, true), (Escape, after_first_esc.0, after_first_esc.1, after_first_esc.2), (Escape, second_esc.0, second_esc.1, second_esc.2)])));
            // Siblings opened and closed in one frame
            rows.push((fm, sm, false, leak(vec![(BOTH, on_top, true, true), (Close(true, true), "Main", false, false)])));
            // Siblings opened the other way round: First, drawn under Second, opens under a modal
            // Second (and takes focus when it's modal itself or none is modal)
            let (first_open, second_closed) = match (fm, sm) {
                (_, true) => ("Second field", if fm { "First field" } else { "Main" }),
                _ => ("First field", "First field"),
            };
            rows.push((fm, sm, false, leak(vec![(Open(false, true), "Second field", false, true), (Open(true, false), first_open, true, true), (Close(false, true), second_closed, true, false), (Close(true, false), "Main", false, false)])));
            // Nested: the inner one is on top, whatever is modal
            rows.push((fm, sm, true, leak(vec![(Open(true, false), "First field", true, false), (Open(false, true), "Second field", true, true), (Close(false, true), "First field", true, false), (Close(true, false), "Main", false, false)])));
            rows.push((fm, sm, true, leak(vec![(Open(true, false), "First field", true, false), (Open(false, true), "Second field", true, true), (Close(true, false), "Main", false, true)])));
            rows.push((fm, sm, true, leak(vec![(BOTH, "Second field", true, true), (Escape, "First field", true, false), (Escape, "Main", false, false)])));
            rows.push((fm, sm, true, leak(vec![(BOTH, "Second field", true, true), (Close(true, true), "Main", false, false)])));
        }
        // Focus outside two non-modal dialogs: Escape closes neither (Main ends its edit)
        rows.push((false, false, false, &[(BOTH, "Second field", true, true), (FocusMain, "Main", true, true), (Escape, "", true, true)]));
        // A bare Second (nothing to focus) nested in First: a non-modal one takes no focus, so
        // First, opening with it, takes it; a modal one leaves nothing focused
        let mut bare: Vec<Row> = Vec::new();
        for fm in [false, true] {
            bare.push((fm, false, true, &[(BOTH, "First field", true, true), (Close(false, true), "First field", true, false), (Close(true, false), "Main", false, false)]));
            bare.push((fm, false, true, &[(Open(true, false), "First field", true, false), (Open(false, true), "First field", true, true)]));
            bare.push((fm, true, true, &[(BOTH, "", true, true), (Close(false, true), "First field", true, false)]));
        }
        let rows = rows.into_iter().map(|r| (false, r)).chain(bare.into_iter().map(|r| (true, r)));
        for (bare, (fm, sm, nested, steps)) in rows {
            let mut h = Harness::new_state(mixed, Mixed { first_modal: fm, second_modal: sm, nested, bare, ..Default::default() });
            // (Each popup drawn on its own, to see the order they're drawn in)
            h.ctx().set_separate_popups(true);
            h.focus(Role::TextInput, "Main");
            for (i, &(step, want, first, second)) in steps.iter().enumerate() {
                let s = h.state_mut();
                match step {
                    Open(f, sec) => {
                        s.first |= f;
                        s.second |= sec;
                    }
                    Close(f, sec) => {
                        s.first &= !f;
                        s.second &= !sec;
                    }
                    Escape => {
                        h.press(Key::Escape);
                    }
                    FocusMain => {
                        h.focus(Role::TextInput, "Main");
                    }
                }
                h.steps(2);
                let case = format!("first modal {fm}, second modal {sm}, nested {nested}, bare {bare}, step {i} {step:?}");
                assert_eq!(focused(&h), want, "{case}");
                assert_eq!((h.state().first, h.state().second), (first, second), "open: {case}");
                // Both open: the one on top (rule 1) is drawn and hit over the other, a non-modal
                // Second behind a modal First under it, though drawn after it
                if first && second {
                    let ids = [h.get(Role::Dialog, "First").id, h.get(Role::Dialog, "Second").id];
                    let name = |id: &crate::context::Id| if *id == ids[0] { "First" } else { "Second" };
                    let painted: Vec<&str> = h.output().popups.iter().filter(|p| ids.contains(&p.id)).map(|p| name(&p.id)).collect();
                    let hit: Vec<&str> = h.ctx().popup_rects().iter().filter(|(id, _)| ids.contains(id)).map(|(id, _)| name(id)).collect();
                    let want = if fm && !sm && !nested { ["Second", "First"] } else { ["First", "Second"] };
                    assert_eq!(painted, want, "drawn bottom to top: {case}");
                    assert_eq!(hit, want, "hit bottom to top: {case}");
                }
            }
            // What has focus takes the keys
            h.type_text("z");
            let s = h.state();
            let typed = [("Main", &s.main), ("First field", &s.a), ("Second field", &s.b)].into_iter().filter(|(_, t)| t.ends_with('z')).map(|(n, _)| n).collect::<Vec<_>>();
            let f = focused(&h);
            let want: Vec<&str> = if f.is_empty() { Vec::new() } else { vec![f.as_str()] };
            assert_eq!(typed, want, "first modal {fm}, second modal {sm}, nested {nested}, bare {bare}");
        }
    }

    /// A modal dialog "First" with a button as wide as it, and after it, outside it, a narrower
    /// non-modal "Second" over the same place, behind it.
    #[derive(Default)]
    struct Overlap {
        ok: u32,
        apply: u32,
    }

    fn overlap(ui: &mut Ui, s: &mut Overlap) {
        let (mut first, mut second) = (true, true);
        super::Dialog::new("First").show(ui, &mut first, |ui| {
            let style = ui.theme().button;
            if ui.button_with("OK", &style, Some(f32::INFINITY)).clicked {
                s.ok += 1;
            }
        });
        super::Dialog::new("Second").modal(false).width(200.0).show(ui, &mut second, |ui| {
            if ui.button("Apply").clicked() {
                s.apply += 1;
            }
        });
    }

    #[test]
    fn a_dialog_behind_the_modal_one_is_drawn_under_it_and_keeps_no_pointer_from_it() {
        let mut h = Harness::new_state(overlap, Overlap::default());
        h.ctx().set_separate_popups(true);
        h.steps(2);
        let (first, second) = (h.get(Role::Dialog, "First"), h.get(Role::Dialog, "Second"));
        let painted: Vec<_> = h.output().popups.iter().map(|p| p.id).collect();
        assert_eq!(painted, [second.id, first.id], "Second is drawn under First, and its backdrop");
        let ok = h.get(Role::Button, "OK").rect;
        let shared = ok.intersect(&second.rect);
        assert!(shared.is_positive(), "OK {ok:?} is partly over Second {:?}", second.rect);
        // In the overlap, the click is OK's
        h.click_at(shared.center());
        assert_eq!((h.state().ok, h.state().apply), (1, 0));
        // Away from it too
        let outside = crate::geom::vec2(if shared.min.x > ok.min.x + 4.0 { ok.min.x + 2.0 } else { ok.max.x - 2.0 }, ok.center().y);
        assert!(!second.rect.contains(outside));
        h.click_at(outside);
        assert_eq!(h.state().ok, 2);
        // Second's own button, behind First, takes no click
        h.click(Role::Button, "Apply");
        assert_eq!(h.state().apply, 0);
    }

    #[derive(Default)]
    struct Stacked {
        outer: bool,
        inner: bool,
        /// The outer one answered from its own content (`close_dialog`).
        answer_outer: bool,
        saved: u32,
    }

    /// A modal dialog drawn in another's content, and a shortcut after both.
    fn stacked(ui: &mut Ui, s: &mut Stacked) {
        let answer = s.answer_outer;
        ui.dialog(&mut s.outer, "Outer", |ui| {
            ui.button("Outer OK");
            ui.dialog(&mut s.inner, "Inner", |ui| {
                ui.button("Inner OK");
            });
            if answer {
                ui.close_dialog();
            }
        });
        if ui.shortcut(Modifiers::COMMAND, Key::S) {
            s.saved += 1;
        }
    }

    #[test]
    fn closing_a_dialog_with_a_modal_one_open_in_it_gives_the_keys_back_in_the_same_frame() {
        // The app closing the outer one
        let mut h = Harness::new_state(stacked, Stacked { outer: true, inner: true, ..Default::default() });
        h.steps(2);
        h.state_mut().outer = false;
        h.run(crate::input::UiInput { events: vec![crate::input::InputEvent::Key(Key::S)], modifiers: Modifiers::COMMAND, ..Default::default() });
        assert_eq!(h.state().saved, 1, "closed by the app");
        // The outer one closing itself
        let mut h = Harness::new_state(stacked, Stacked { outer: true, inner: true, ..Default::default() });
        h.steps(2);
        h.state_mut().answer_outer = true;
        h.run(crate::input::UiInput { events: vec![crate::input::InputEvent::Key(Key::S)], modifiers: Modifiers::COMMAND, ..Default::default() });
        assert!(!h.state().outer);
        assert_eq!(h.state().saved, 1, "closed by close_dialog");
        // (With only the outer one open, as it always was)
        let mut h = Harness::new_state(stacked, Stacked { outer: true, ..Default::default() });
        h.steps(2);
        h.state_mut().outer = false;
        h.run(crate::input::UiInput { events: vec![crate::input::InputEvent::Key(Key::S)], modifiers: Modifiers::COMMAND, ..Default::default() });
        assert_eq!(h.state().saved, 1);
    }

    /// A menu bar with File (New, Open), a context menu on Doc, Ctrl+O opening a dialog with OK
    /// (or, `busy`, a modal one with nothing focusable), and a log of menu items chosen.
    #[derive(Default)]
    struct Menus {
        dialog: bool,
        busy: bool,
        log: Vec<&'static str>,
    }

    fn menus(ui: &mut Ui, s: &mut Menus) {
        ui.menu_bar(|ui| {
            ui.menu("File", |ui| {
                ui.menu_item("New");
                if ui.menu_item("Open").clicked() {
                    s.dialog = true;
                }
            });
        });
        let doc = ui.button("Doc");
        ui.context_menu(&doc, |ui| {
            if ui.menu_item("Cut").clicked() {
                s.log.push("cut");
            }
            ui.menu_item("Paste");
        });
        ui.button("Body");
        if ui.shortcut(Modifiers::COMMAND, Key::O) {
            s.dialog = true;
        }
        let mut open = s.dialog;
        super::Dialog::new("Open file").closable(!s.busy).show(ui, &mut open, |ui| {
            if s.busy {
                ui.label("Working");
            } else {
                ui.button("OK");
            }
        });
        s.dialog = open;
    }

    #[test]
    fn a_dialog_opened_while_a_menu_is_open_closes_it_and_gives_focus_back_to_what_had_it_before() {
        // A menu bar's menu open from the keyboard, focus on Body before: Ctrl+O
        let mut h = Harness::new_state(menus, Menus::default());
        h.press(Key::Tab).press(Key::Tab);
        assert_eq!(focused(&h), "Body");
        h.press(Key::F10).press(Key::Down);
        assert_eq!(focused(&h), "New");
        h.shortcut(Modifiers::COMMAND, Key::O);
        h.steps(2);
        assert_eq!((focused(&h).as_str(), h.all(Role::Menu).len()), ("OK", 0), "the menu closed");
        h.press(Key::Escape);
        h.steps(2);
        assert_eq!(focused(&h), "Body", "back to where it was before the menu");
        // Its own item opening it
        h.press(Key::F10).press(Key::Down).press(Key::Down).press(Key::Enter);
        h.steps(2);
        assert_eq!(focused(&h), "OK");
        h.press(Key::Escape);
        h.steps(2);
        assert_eq!(focused(&h), "Body");
        // A context menu open on Doc, and the app opening the dialog
        let mut h = Harness::new_state(menus, Menus::default());
        h.press(Key::Tab);
        assert_eq!(focused(&h), "Doc");
        h.shortcut(Modifiers::SHIFT, Key::F10);
        assert_eq!(focused(&h), "Cut");
        h.state_mut().dialog = true;
        h.steps(2);
        assert_eq!((focused(&h).as_str(), h.all(Role::Menu).len()), ("OK", 0));
        h.press(Key::Escape);
        h.steps(2);
        assert_eq!(focused(&h), "Doc");
    }

    #[test]
    fn a_modal_dialog_with_nothing_focusable_closes_a_menu_open_under_it() {
        let mut h = Harness::new_state(menus, Menus { busy: true, ..Default::default() });
        h.press(Key::Tab);
        h.shortcut(Modifiers::SHIFT, Key::F10);
        assert_eq!(h.all(Role::Menu).len(), 1);
        h.state_mut().dialog = true;
        h.steps(2);
        assert_eq!(h.all(Role::Menu).len(), 0, "closed under the dialog");
        h.press(Key::Down).press(Key::Enter);
        assert!(h.state().log.is_empty(), "its items took no keys");
        h.state_mut().dialog = false;
        h.steps(2);
        assert_eq!((focused(&h).as_str(), h.all(Role::Menu).len()), ("Doc", 0));
    }

    /// A Body button, a dropdown (Quality) and a colour picker (Colour), and a dialog the app
    /// opens (`dialog`), modal or not, with OK in it.
    #[derive(Default)]
    struct Popups {
        dialog: bool,
        modal: bool,
        quality: usize,
        rgba: [f32; 4],
    }

    fn popups(ui: &mut Ui, s: &mut Popups) {
        ui.button("Body");
        ui.combo("Quality", &mut s.quality, &["Low", "Medium", "High"]);
        ui.color_edit(&mut s.rgba, "Colour");
        let mut open = s.dialog;
        super::Dialog::new("Settings").modal(s.modal).show(ui, &mut open, |ui| {
            ui.button("OK");
        });
        s.dialog = open;
    }

    fn expanded<S>(h: &Harness<S>, role: Role, label: &str) -> Option<bool> {
        h.get(role, label).expanded
    }

    /// The app opening the dialog, then Escape closing it: what is focused with it open, and
    /// once it's closed.
    fn open_and_escape(h: &mut Harness<Popups>) -> (String, String) {
        h.state_mut().dialog = true;
        h.steps(2);
        let open = focused(h);
        h.press(Key::Escape);
        h.steps(2);
        (open, focused(h))
    }

    #[test]
    fn a_dialog_opened_while_focus_is_in_a_dropdown_list_closes_it_and_gives_focus_back_to_its_field() {
        for modal in [true, false] {
            let mut h = Harness::new_state(popups, Popups { modal, ..Default::default() });
            h.press(Key::Tab).press(Key::Tab).press(Key::Enter);
            assert_eq!(expanded(&h, Role::ComboBox, "Quality"), Some(true));
            h.focus(Role::ListBoxOption, "Medium");
            assert_eq!(focused(&h), "Medium");
            let (open, back) = open_and_escape(&mut h);
            assert_eq!(open, "OK", "modal {modal}");
            assert_eq!(back, "Quality", "back to the field, not the option gone with its list (modal {modal})");
            assert_eq!(expanded(&h, Role::ComboBox, "Quality"), Some(false), "the list closed (modal {modal})");
            assert!(h.all(Role::ListBoxOption).is_empty(), "modal {modal}");
            assert_eq!(h.state().quality, 0, "nothing chosen (modal {modal})");
        }
    }

    #[test]
    fn a_dialog_opened_while_focus_is_in_a_colour_picker_closes_it_and_gives_focus_back_to_its_swatch() {
        for modal in [true, false] {
            let mut h = Harness::new_state(popups, Popups { modal, rgba: [1.0, 0.0, 0.0, 1.0], ..Default::default() });
            h.focus(Role::ColorWell, "Colour");
            h.press(Key::Enter);
            assert_eq!(expanded(&h, Role::ColorWell, "Colour"), Some(true));
            h.focus(Role::Slider, "Alpha");
            assert_eq!(focused(&h), "Alpha");
            let (open, back) = open_and_escape(&mut h);
            assert_eq!(open, "OK", "modal {modal}");
            assert_eq!(back, "Colour", "back to the swatch (modal {modal})");
            assert_eq!(expanded(&h, Role::ColorWell, "Colour"), Some(false), "the picker closed (modal {modal})");
            assert!(h.query(Role::Slider, "Alpha").is_none(), "modal {modal}");
        }
    }

    #[test]
    fn only_a_modal_dialog_closes_a_dropdown_or_picker_open_while_focus_is_elsewhere() {
        for modal in [true, false] {
            // The list open, focus gone on to Body
            let mut h = Harness::new_state(popups, Popups { modal, ..Default::default() });
            h.focus(Role::ComboBox, "Quality");
            h.press(Key::Enter);
            h.focus(Role::Button, "Body");
            assert_eq!(expanded(&h, Role::ComboBox, "Quality"), Some(true));
            let (open, back) = open_and_escape(&mut h);
            assert_eq!((open.as_str(), back.as_str()), ("OK", "Body"), "modal {modal}");
            assert_eq!(expanded(&h, Role::ComboBox, "Quality"), Some(!modal), "modal {modal}");
            // The picker
            let mut h = Harness::new_state(popups, Popups { modal, ..Default::default() });
            h.focus(Role::ColorWell, "Colour");
            h.press(Key::Enter);
            h.focus(Role::Button, "Body");
            assert_eq!(expanded(&h, Role::ColorWell, "Colour"), Some(true));
            let (open, back) = open_and_escape(&mut h);
            assert_eq!((open.as_str(), back.as_str()), ("OK", "Body"), "modal {modal}");
            assert_eq!(expanded(&h, Role::ColorWell, "Colour"), Some(!modal), "modal {modal}");
        }
    }

    /// Whether `r` is all in the 400 by 300 window (seen, not past an edge).
    fn in_window(r: crate::geom::Rect) -> bool {
        r.min.x >= -0.5 && r.min.y >= -0.5 && r.max.x <= 400.5 && r.max.y <= 300.5
    }

    /// A dialog with `n` buttons, `d0` on.
    fn buttons_dialog(ui: &mut Ui, n: &mut usize) {
        ui.button("Behind");
        let mut open = true;
        ui.dialog(&mut open, "Tall", |ui| {
            for i in 0..*n {
                ui.button(&format!("d{i}"));
            }
        });
    }

    /// A dialog taller than the window scrolls: Tab reaches its widgets past the window's bottom
    /// in sight, not where no one sees them.
    #[test]
    fn a_dialog_taller_than_the_window_scrolls_to_the_widget_tab_focuses() {
        let mut h = Harness::new_state(buttons_dialog, 40);
        h.set_size(crate::vec2(400.0, 300.0));
        h.steps(3);
        for _ in 0..30 {
            h.press(Key::Tab);
        }
        h.steps(2);
        let f = h.focused().unwrap();
        assert_eq!(f.label, "d30");
        assert!(in_window(f.rect), "d30 is in sight: {:?}", f.rect);
        assert!(h.get(Role::Button, "d0").offscreen, "scrolled past the first");
        // The dialog itself is in the window
        assert!(in_window(h.get(Role::Dialog, "Tall").rect));
    }

    /// Content growing past the window starts it scrolling, the widget focused in it keeping
    /// focus (its id doesn't change), and shrinking back stops it.
    #[test]
    fn a_dialog_starting_or_stopping_scrolling_keeps_focus_where_it_is() {
        let mut h = Harness::new_state(buttons_dialog, 3);
        h.set_size(crate::vec2(400.0, 300.0));
        h.steps(3);
        h.press(Key::Tab);
        h.steps(1);
        assert_eq!(h.focused().unwrap().label, "d1");
        assert!(h.query(Role::ScrollView, "").is_none(), "no scrolling while it fits");
        *h.state_mut() = 40;
        h.steps(3);
        h.get(Role::ScrollView, "");
        assert_eq!(h.focused().unwrap().label, "d1");
        *h.state_mut() = 3;
        h.steps(3);
        assert!(h.query(Role::ScrollView, "").is_none());
        assert_eq!(h.focused().unwrap().label, "d1");
    }

    /// A dialog "Log" with its first button, "Top", focused, and `n` labels.
    #[derive(Default)]
    struct TopLog {
        n: usize,
        hits: u32,
    }

    fn log_dialog(ui: &mut Ui, s: &mut TopLog) {
        let mut open = true;
        ui.dialog(&mut open, "Log", |ui| {
            if ui.button("Top").clicked() {
                s.hits += 1;
            }
            for i in 0..s.n {
                ui.label(&format!("line {i}"));
            }
        });
    }

    /// A dialog scrolled by the wheel, then not scrolling (the window grew), starts scrolling
    /// again from its top, where the widget focused in it was in sight, not from where the wheel
    /// left it: Enter on the first frame it scrolls again reaches the focused button, whether the
    /// window shrank back or its content grew past it (2026-12-03: its scroll area kept its
    /// offset while it wasn't drawn, so the button was out of view, and the key was lost).
    #[test]
    fn a_dialog_scrolling_again_starts_from_its_top() {
        for how in ["window", "content"] {
            let mut h = Harness::new_state(log_dialog, TopLog { n: if how == "window" { 30 } else { 20 }, hits: 0 });
            h.set_size(crate::vec2(400.0, 300.0));
            h.steps(4);
            assert_eq!(h.focused().unwrap().label, "Top", "{how}");
            let d = h.get(Role::Dialog, "Log").rect;
            h.scroll_at(d.center(), crate::vec2(0.0, -400.0));
            h.steps(2);
            assert!(h.get(Role::Button, "Top").offscreen, "{how}: the wheel scrolled it away");
            h.set_size(crate::vec2(400.0, if how == "window" { 1200.0 } else { 800.0 }));
            h.steps(4);
            assert!(h.query(Role::ScrollView, "").is_none(), "{how}: not scrolling");
            assert!(!h.get(Role::Button, "Top").offscreen);
            if how == "window" {
                h.set_size(crate::vec2(400.0, 300.0));
                h.step();
            } else {
                // (A line a frame, the tenth taking it past the window: Enter as it's added)
                for _ in 0..9 {
                    h.state_mut().n += 1;
                    h.step();
                }
                assert!(h.query(Role::ScrollView, "").is_none(), "fits until the last line");
                h.state_mut().n += 1;
            }
            h.press(Key::Enter);
            h.steps(3);
            assert!(!h.get(Role::Button, "Top").offscreen, "{how}: in sight");
            assert_eq!(h.state().hits, 1, "{how}: Enter reached it");
        }
    }

    #[derive(Default)]
    struct Opens {
        open: bool,
    }

    fn opened_by_a_button(ui: &mut Ui, s: &mut Opens) {
        if ui.button("Open").clicked() {
            s.open = true;
        }
        ui.dialog(&mut s.open, "Fill", |ui| {
            ui.label("top");
            ui.scroll_area("sa", f32::INFINITY, |ui| {
                for i in 0..60 {
                    ui.button(&format!("r{i}"));
                }
            });
        });
    }

    /// A dialog is placed by the size it was drawn at last frame: opening, or its size changing,
    /// it's drawn again (with no input coming) until it's where it stays.
    #[test]
    fn a_dialog_opened_is_drawn_again_until_it_settles() {
        let mut h = Harness::new_state(opened_by_a_button, Opens::default());
        h.set_size(crate::vec2(400.0, 300.0));
        h.steps(2);
        h.click(Role::Button, "Open");
        let mut repaint = h.output().needs_repaint;
        assert!(repaint, "drawn again once it's opened");
        let mut frames = 0;
        while repaint {
            frames += 1;
            assert!(frames <= 2 * super::SETTLE as usize, "it settles");
            repaint = h.step().needs_repaint;
        }
        let settled = h.get(Role::Dialog, "Fill").rect;
        h.step();
        assert_eq!(h.get(Role::Dialog, "Fill").rect, settled, "where it stays");
        assert!(in_window(settled));
    }

    /// An idle dialog stays exactly where it settled, frame after frame, at any window size and scale: placed by its
    /// own size, which is measured from where it was placed, it moved by a ten-thousandth of a point and back every
    /// frame (2026-12-09: the Add Trigger dialog, whose fields' scroll area then showed its scrollbar every other frame).
    #[test]
    fn an_idle_dialog_keeps_the_same_place_frame_after_frame() {
        use crate::geom::vec2;
        let mut wobbled = Vec::new();
        for ppp in [1.0, 1.25, 1.5, 2.0] {
            for at in 0..60 {
                let (height, rows) = (500.0 + at as f32 * 7.37, 3 + at % 9);
                let mut h = Harness::new_state(
                    move |ui, open: &mut bool| {
                        super::Dialog::new("Placed").show(ui, open, |ui| {
                            for i in 0..rows {
                                ui.label(&format!("Row {i} of what it holds"));
                            }
                            ui.add_space(0.37 * rows as f32);
                            ui.button("Done");
                        });
                    },
                    true,
                );
                h.ctx().set_pixels_per_point(ppp);
                h.set_size(vec2(900.0, height)).steps(2 * super::SETTLE as usize + 4);
                let settled = h.get(Role::Dialog, "Placed").rect;
                for _ in 0..12 {
                    h.step();
                    let now = h.get(Role::Dialog, "Placed").rect;
                    if now != settled {
                        wobbled.push((ppp, height, rows, settled, now));
                        break;
                    }
                }
            }
        }
        assert!(wobbled.is_empty(), "moved while idle: {wobbled:?}");
    }

    #[test]
    fn settling_stops_after_a_bounded_number_of_frames() {
        use crate::geom::vec2;
        let (mut n, mut again) = (0, true);
        let mut frames = 0;
        while again {
            // (A size that keeps changing)
            (again, n) = super::settle(vec2(10.0, frames as f32), vec2(10.0, frames as f32 + 1.0), n);
            frames += 1;
            assert!(frames < 100);
        }
        assert_eq!(frames, super::SETTLE as usize + 1);
        assert_eq!(super::settle(vec2(1.0, 1.0), vec2(1.0, 1.0), n), (false, 0), "unchanged starts the count again");
    }

    #[derive(Default)]
    struct Long {
        open: bool,
        answer: Option<bool>,
    }

    fn long_confirm(ui: &mut Ui, s: &mut Long) {
        if ui.button("Open").clicked() {
            s.open = true;
        }
        let message = "This will delete a great many files from the project folder. ".repeat(12);
        if let Some(a) = ui.confirm_dialog(&mut s.open, "Delete?", &message, "Delete", "Keep") {
            s.answer = Some(a);
        }
    }

    /// A dialog opening taller than the window scrolls to the widget it focuses, so the keys
    /// reach it (2026-12-03: its default button was out of view, and Enter did nothing).
    #[test]
    fn a_dialog_opening_taller_than_the_window_scrolls_to_the_widget_it_focuses() {
        let mut h = Harness::new_state(long_confirm, Long::default());
        h.set_size(crate::vec2(400.0, 260.0));
        h.steps(2);
        h.focus(Role::Button, "Open");
        h.press(Key::Enter);
        h.steps(3);
        assert!(h.query(Role::ScrollView, "").is_some(), "it scrolls");
        assert_eq!(h.focused().unwrap().label, "Delete");
        assert!(!h.get(Role::Button, "Delete").offscreen, "in view");
        h.press(Key::Enter);
        h.steps(2);
        assert_eq!(h.state().answer, Some(true));
    }

    fn growing(ui: &mut Ui, n: &mut usize) {
        ui.button("Behind");
        let mut open = true;
        ui.dialog(&mut open, "Grow", |ui| {
            ui.push_id("rows", |ui| {
                for i in 0..*n {
                    ui.label(&format!("row {i}"));
                }
            });
            if ui.button("Add").clicked() {
                *n += 1;
            }
        });
    }

    /// The widget focused in a dialog is kept in view as its content grows past the window and
    /// on: it starts scrolling with the widget in view, and the keys keep reaching it.
    #[test]
    fn the_widget_focused_stays_in_view_as_a_dialog_grows_past_the_window() {
        let mut h = Harness::new_state(growing, 0);
        h.set_size(crate::vec2(400.0, 300.0));
        h.steps(3);
        h.focus(Role::Button, "Add");
        for _ in 0..15 {
            h.press(Key::Enter);
            h.steps(3);
        }
        assert_eq!(*h.state(), 15, "every Enter added a row");
        assert!(h.query(Role::ScrollView, "").is_some(), "it scrolls");
        assert_eq!(h.focused().unwrap().label, "Add");
        assert!(!h.get(Role::Button, "Add").offscreen, "in view");
    }

    /// Content filling a dialog's height fits whatever the window's height: a dialog that
    /// scrolled when the window shrank stops once it's drawn to fit, leaving the one scroll area
    /// its content has (2026-12-03: it kept scrolling, two scrollbars one in the other).
    #[test]
    fn a_dialog_with_content_filling_it_stops_scrolling_when_it_fits() {
        let mut h = Harness::new_state(opened_by_a_button, Opens { open: true });
        h.set_size(crate::vec2(400.0, 600.0));
        h.steps(12);
        assert_eq!(h.all(Role::ScrollView).len(), 1, "the list's own");
        h.set_size(crate::vec2(400.0, 580.0));
        h.steps(30);
        assert_eq!(h.all(Role::ScrollView).len(), 1, "the list's own, the dialog not scrolling");
        assert!(!h.output().needs_repaint, "settled");
    }

    fn tall_with_inner(ui: &mut Ui, inner: &mut bool) {
        ui.button("Behind");
        let mut open = true;
        ui.dialog(&mut open, "Outer", |ui| {
            for i in 0..40 {
                let b = ui.button(&format!("d{i}"));
                if i == 39 {
                    ui.dialog_default(&b);
                }
            }
            ui.dialog(inner, "Inner", |ui| {
                ui.button("Inside");
            });
        });
    }

    /// A scrolling dialog focusing its default widget again, as one in it closes with nowhere in
    /// it to give focus back to, scrolls to it.
    #[test]
    fn a_scrolling_dialog_focusing_its_default_again_scrolls_to_it() {
        let mut h = Harness::new_state(tall_with_inner, true);
        h.set_size(crate::vec2(400.0, 300.0));
        h.steps(3);
        assert_eq!(h.focused().unwrap().label, "Inside");
        h.press(Key::Escape);
        h.steps(3);
        assert!(!*h.state(), "the inner one closed");
        assert_eq!(h.focused().unwrap().label, "d39");
        assert!(!h.get(Role::Button, "d39").offscreen, "in view");
    }

    struct Log {
        lines: usize,
        grow: bool,
        inner: bool,
    }

    fn log(ui: &mut Ui, s: &mut Log) {
        let mut open = true;
        ui.dialog(&mut open, "Log", |ui| {
            if s.inner {
                ui.scroll_area("rows", 120.0, |ui| {
                    for i in 0..30 {
                        ui.button(&format!("row {i}"));
                    }
                });
            } else {
                ui.button("Top");
            }
            for i in 0..s.lines {
                ui.label(&format!("line {i}"));
            }
        });
        if s.grow {
            s.lines += 1;
        }
    }

    /// A scrolling dialog whose content keeps growing (a streaming log) leaves the view where
    /// the user scrolled it, its focused widget out of view (2026-12-03: every line added pulled
    /// the view back to the focused button).
    #[test]
    fn a_growing_dialog_leaves_its_focused_widget_scrolled_out_of_view() {
        let mut h = Harness::new_state(log, Log { lines: 40, grow: false, inner: false });
        h.set_size(crate::vec2(400.0, 300.0));
        h.steps(6);
        assert_eq!(h.focused().unwrap().label, "Top");
        assert!(!h.get(Role::Button, "Top").offscreen, "in view as it opens");
        let d = h.get(Role::Dialog, "Log").rect;
        h.scroll_at(d.center(), crate::vec2(0.0, -300.0));
        h.steps(3);
        assert!(h.get(Role::Button, "Top").offscreen, "scrolled out of view");
        h.state_mut().grow = true;
        for _ in 0..6 {
            h.step();
            assert!(h.get(Role::Button, "Top").offscreen, "left out of view as it grows");
        }
        assert_eq!(h.focused().unwrap().label, "Top");
    }

    /// The same for a row of a scroll area in it: focused, then scrolled out of view with the
    /// dialog, it stays there as the dialog grows.
    #[test]
    fn a_growing_dialog_leaves_a_focused_row_of_its_scroll_area_out_of_view() {
        let mut h = Harness::new_state(log, Log { lines: 40, grow: false, inner: true });
        h.set_size(crate::vec2(400.0, 300.0));
        h.steps(6);
        h.focus(Role::Button, "row 2");
        h.steps(2);
        assert!(!h.get(Role::Button, "row 2").offscreen, "in view");
        let d = h.get(Role::Dialog, "Log").rect;
        // (Below the inner scroll area, so the dialog's own view scrolls)
        h.scroll_at(crate::vec2(d.center().x, d.max.y - 20.0), crate::vec2(0.0, -400.0));
        h.steps(3);
        assert!(h.get(Role::Button, "row 2").offscreen, "scrolled out of view");
        h.state_mut().grow = true;
        for _ in 0..6 {
            h.step();
            assert!(h.get(Role::Button, "row 2").offscreen, "left out of view as it grows");
        }
        assert_eq!(h.focused().unwrap().label, "row 2");
    }

    /// A growing dialog scrolled by the wheel leaves its focused widget where the wheel took it,
    /// whether it grows every frame or only in the frame the wheel turns (2026-12-03: the widget
    /// counted as in view where it was drawn, before the wheel moved it, and was pulled back).
    #[test]
    fn the_wheel_scrolling_a_growing_dialog_leaves_its_focused_widget_out_of_view() {
        for every_frame in [true, false] {
            let mut h = Harness::new_state(log, Log { lines: 40, grow: every_frame, inner: false });
            h.set_size(crate::vec2(400.0, 300.0));
            h.steps(6);
            assert_eq!(h.focused().unwrap().label, "Top");
            assert!(!h.get(Role::Button, "Top").offscreen, "in view as it opens");
            let d = h.get(Role::Dialog, "Log").rect;
            if !every_frame {
                // (One line more, drawn in the frame the wheel turns)
                h.state_mut().lines += 1;
            }
            h.scroll_at(d.center(), crate::vec2(0.0, -300.0));
            for _ in 0..4 {
                h.step();
                assert!(h.get(Role::Button, "Top").offscreen, "left out of view (growing every frame: {every_frame})");
            }
            assert_eq!(h.focused().unwrap().label, "Top");
        }
    }

    /// Only the widget focused as last drawn counts as in view: one in view, then unfocused and
    /// scrolled out of view, then focused by the app (which doesn't scroll to it) isn't pulled
    /// back into view as the dialog grows (2026-12-03: it still counted from when it was focused
    /// before).
    #[test]
    fn a_growing_dialog_leaves_a_widget_focused_again_out_of_view() {
        let mut h = Harness::new_state(log, Log { lines: 40, grow: false, inner: false });
        h.set_size(crate::vec2(400.0, 300.0));
        h.steps(6);
        let top = h.get(Role::Button, "Top").id;
        assert_eq!(h.focused().map(|n| n.id), Some(top));
        h.ctx().memory.set_focus(None);
        h.steps(2);
        let d = h.get(Role::Dialog, "Log").rect;
        h.scroll_at(d.center(), crate::vec2(0.0, -300.0));
        h.steps(2);
        assert!(h.get(Role::Button, "Top").offscreen, "scrolled out of view");
        h.state_mut().grow = true;
        h.steps(2);
        h.ctx().request_focus(top);
        for _ in 0..4 {
            h.step();
            assert!(h.get(Role::Button, "Top").offscreen, "left out of view as it grows");
        }
        assert_eq!(h.focused().map(|n| n.id), Some(top));
    }

    #[derive(Default)]
    struct Page {
        open: bool,
        presses: usize,
    }

    fn page(ui: &mut Ui, s: &mut Page) {
        ui.scroll_area("page", f32::INFINITY, |ui| {
            for i in 0..30 {
                if ui.button(&format!("b{i}")).clicked() {
                    s.presses += 1;
                    s.open = true;
                }
            }
        });
        ui.dialog(&mut s.open, "Modal", |ui| {
            ui.button("OK");
        });
    }

    /// Focus given back as a dialog closes is scrolled into view, so the keys reach it
    /// (2026-12-03: the window shrank while the dialog was open, and Enter on the button focus
    /// went back to, out of view, did nothing).
    #[test]
    fn focus_given_back_as_a_dialog_closes_is_scrolled_into_view() {
        let mut h = Harness::new_state(page, Page::default());
        h.set_size(crate::vec2(400.0, 600.0));
        h.steps(2);
        h.focus(Role::Button, "b12");
        h.press(Key::Enter);
        h.steps(2);
        assert!(h.state().open);
        h.set_size(crate::vec2(400.0, 200.0));
        h.steps(2);
        h.press(Key::Escape);
        h.steps(2);
        assert!(!h.state().open);
        assert_eq!(h.focused().unwrap().label, "b12");
        assert!(!h.get(Role::Button, "b12").offscreen, "in view");
        h.press(Key::Enter);
        h.steps(2);
        assert_eq!(h.state().presses, 2, "Enter pressed it");
    }

    struct Stream {
        lines: usize,
        stop_at: usize,
    }

    fn stream(ui: &mut Ui, s: &mut Stream) {
        if s.lines < s.stop_at {
            s.lines += 1;
        }
        let n = s.lines;
        let mut open = true;
        ui.dialog(&mut open, "Log", |ui| {
            ui.add_space(n as f32 * 40.0);
            ui.button("Close");
        });
    }

    /// A dialog that grew for more frames than it's drawn again for, and stopped in the frame it
    /// first went past the window's bottom, is drawn again, scrolling, in the window (2026-12-03:
    /// it was left past the window's bottom, nothing drawing it again).
    #[test]
    fn a_dialog_that_stops_growing_as_it_passes_the_window_is_drawn_again_in_it() {
        let size = crate::vec2(400.0, 700.0);
        // The first count of lines that doesn't fit, from content growing a line a frame
        let mut h = Harness::new_state(stream, Stream { lines: 0, stop_at: 100 });
        h.set_size(size);
        let mut over = None;
        while over.is_none() {
            h.step();
            if h.get(Role::Dialog, "Log").rect.max.y > size.y + 0.5 {
                over = Some(h.state().lines);
            }
            assert!(h.state().lines < 100);
        }
        let over = over.unwrap();
        assert!(over > super::SETTLE as usize + 1, "grew for longer than it settles for");
        // Growing as far, and stopping there; then drawn while a frame is asked for
        let mut h = Harness::new_state(stream, Stream { lines: 0, stop_at: over });
        h.set_size(size);
        while h.state().lines < over {
            h.step();
        }
        let mut frames = 0;
        while h.output().needs_repaint {
            h.step();
            frames += 1;
            assert!(frames < 20, "it settles");
        }
        let d = h.get(Role::Dialog, "Log").rect;
        assert!(d.max.y <= size.y + 0.5, "in the window: {d:?}");
        assert!(h.query(Role::ScrollView, "").is_some(), "it scrolls");
    }

    #[derive(Default)]
    struct Lines {
        open: bool,
        hits: u32,
    }

    /// A dialog of a button and sixty lines, a button after them.
    fn lines_dialog(ui: &mut Ui, s: &mut Lines) {
        if ui.button("Open").clicked() {
            s.open = true;
        }
        let mut hits = 0;
        ui.dialog(&mut s.open, "Log", |ui| {
            if ui.button("Top").clicked() {
                hits += 1;
            }
            for i in 0..60 {
                ui.label(&format!("line {i}"));
            }
            ui.button("Bottom");
        });
        s.hits += hits;
    }

    /// A dialog of sixty lines, nothing in it taking focus.
    fn text_dialog(ui: &mut Ui, s: &mut Lines) {
        if ui.button("Open").clicked() {
            s.open = true;
        }
        ui.dialog(&mut s.open, "Log", |ui| {
            for i in 0..60 {
                ui.label(&format!("line {i}"));
            }
        });
    }

    /// A dialog scrolled by the wheel, closed, and opened again starts at its top, as it did the
    /// first time.
    #[test]
    fn a_dialog_opened_again_starts_at_its_top() {
        let mut h = Harness::new_state(text_dialog, Lines::default());
        h.set_size(crate::vec2(400.0, 300.0));
        h.steps(2);
        h.click(Role::Button, "Open");
        h.steps(4);
        assert!(!h.get_label("line 0").offscreen, "opens at its top");
        let d = h.get(Role::Dialog, "Log").rect;
        h.hover_at(d.center());
        h.scroll_at(d.center(), crate::vec2(0.0, -400.0));
        h.steps(2);
        assert!(h.get_label("line 0").offscreen, "the wheel scrolled it");
        h.press(Key::Escape);
        h.steps(2);
        assert!(h.query(Role::Dialog, "Log").is_none(), "closed");
        h.click(Role::Button, "Open");
        h.steps(4);
        assert!(!h.get_label("line 0").offscreen, "opened again at its top");
    }

    /// Enter, however soon after a dialog scrolled to its bottom is opened again, presses its
    /// default (first) button, as it did the first time.
    #[test]
    fn enter_in_a_dialog_opened_again_reaches_its_first_button() {
        for wait in 0..4 {
            let mut h = Harness::new_state(lines_dialog, Lines::default());
            h.set_size(crate::vec2(400.0, 300.0));
            h.steps(2);
            h.click(Role::Button, "Open");
            h.steps(wait);
            h.press(Key::Enter);
            h.steps(2);
            assert_eq!(h.state().hits, 1, "wait {wait}: first opened");
            h.state_mut().open = true;
            h.steps(4);
            let d = h.get(Role::Dialog, "Log").rect;
            h.hover_at(d.center());
            h.scroll_at(d.center(), crate::vec2(0.0, -4000.0));
            h.steps(2);
            assert!(h.get(Role::Button, "Top").offscreen, "wait {wait}: the wheel scrolled it");
            h.press(Key::Escape);
            h.steps(2);
            assert!(h.query(Role::Dialog, "Log").is_none());
            h.click(Role::Button, "Open");
            h.steps(wait);
            h.press(Key::Enter);
            h.steps(2);
            assert_eq!(h.state().hits, 2, "wait {wait}: opened again");
        }
    }
}
