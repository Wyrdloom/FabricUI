//! Toasts: messages that come and go, stacked in the window's bottom right corner. Each shows
//! for a while (counted in the frames' time, and not while the pointer is on it), and can be
//! closed. A screen reader reads them out as they come, without focus moving.

use crate::access::Role;
use crate::context::{Context, CursorIcon, Id};
use crate::geom::{Rect, vec2};
use crate::paint::LayerId;
use crate::text::Galley;
use crate::theme::Variant;
use crate::ui::{Sense, Ui};

/// Where the toasts are kept, in the context's memory.
const TOASTS: Id = Id(0x00fa_b51c_7057_0001);
/// Seconds a toast slides in over.
const SLIDE: f64 = super::animate::ENTER;
/// How far a toast slides, coming and going.
const SLIDE_BY: f32 = 40.0;
/// The most toasts kept: with more, the oldest go. (Those with no room wait their turn, their time not
/// counting, so an app reporting the same failure again and again while its window isn't drawn would keep
/// every one, and show them for days after.)
const MOST_KEPT: usize = 100;

/// A message to show for a while (`Context::toast`).
#[derive(Clone, Debug, PartialEq)]
pub struct Toast {
    pub text: String,
    pub variant: Variant,
    /// Seconds it shows (with the pointer off it).
    pub duration: f64,
}

impl Toast {
    /// `text` as information, for 5 seconds.
    pub fn new(text: impl Into<String>) -> Toast {
        Toast { text: text.into(), variant: Variant::Info, duration: 5.0 }
    }
    pub fn success(text: impl Into<String>) -> Toast {
        Toast::new(text).variant(Variant::Success)
    }
    pub fn warning(text: impl Into<String>) -> Toast {
        Toast::new(text).variant(Variant::Warning)
    }
    /// An error, for 8 seconds (there's more to read).
    pub fn error(text: impl Into<String>) -> Toast {
        Toast { duration: 8.0, ..Toast::new(text).variant(Variant::Error) }
    }
    pub fn variant(mut self, variant: Variant) -> Toast {
        self.variant = variant;
        self
    }
    pub fn duration(mut self, seconds: f64) -> Toast {
        self.duration = seconds;
        self
    }
}

/// A toast being shown.
struct Shown {
    id: u64,
    toast: Toast,
    /// Seconds it has left, and when it came.
    left: f64,
    born: Option<f64>,
    /// Where it was last drawn.
    rect: Rect,
}

/// A toast gone (its time up, closed, or taken away), sliding and fading out where it was, taking
/// nothing.
struct Going {
    toast: Toast,
    rect: Rect,
    /// When it started to go (its first frame drawn going).
    since: Option<f64>,
}

/// The toasts being shown, oldest first.
#[derive(Default)]
pub struct Toasts {
    shown: Vec<Shown>,
    going: Vec<Going>,
    next: u64,
    /// The last frame's time (time passes between frames), and its number.
    last_time: Option<f64>,
    last_frame: Option<u64>,
    /// The toasts drawn last frame, oldest first, and the last widget outside them to have
    /// focus: where focus goes when a toast whose Dismiss has it goes.
    drawn: Vec<u64>,
    outside: Option<Id>,
}

/// Toast `id`'s Dismiss button.
fn close_id(id: u64) -> Id {
    TOASTS.with(id).with("close")
}

/// Focus on the Dismiss of a toast that went (closed, its time up, taken away by the app, or no
/// longer drawn, with no room for it) moves to the next toast's Dismiss, or the one before it,
/// or back to where it was before the toasts, while that's still there (2026-12-03: it went to a
/// field gone with the dialog it was in, or a tab long closed): to nothing only when none is.
/// `on` is where in `drawn` (last frame's toasts) focus was, and `now` the toasts drawn this
/// frame (called after the rest of the UI, so what can take focus this frame is known).
fn refocus(ctx: &mut Context, drawn: &[u64], on: Option<usize>, now: &[u64]) {
    let Some(k) = on else { return };
    let t = ctx.state::<Toasts>(TOASTS);
    if now.contains(&drawn[k]) {
        return;
    }
    let left = |id: &&u64| now.contains(id);
    // (Or one first drawn this frame, newer than it, that pushed it out)
    let to = drawn[k + 1..].iter().find(left).or_else(|| drawn[..k].iter().rev().find(left)).or_else(|| now.iter().find(|id| **id > drawn[k])).map(|id| close_id(*id));
    let outside = t.outside.filter(|o| ctx.memory.focusable_now.contains(o));
    match to.or(outside) {
        Some(to) => {
            ctx.request_focus(to);
            ctx.give_focus_back(Some(to));
        }
        None => ctx.memory.set_focus(None),
    }
}

/// Dialog `scope` closing, focus going back to `to`: a toast's Dismiss, when it goes, gives focus
/// there, not to a widget in the dialog (as the dialogs' own focus to give back is moved).
pub(crate) fn dialog_closed(ctx: &mut Context, scope: Id, to: Option<Id>) {
    let outside = ctx.state::<Toasts>(TOASTS).outside;
    if outside.is_some_and(|o| ctx.memory.in_scope(o, scope)) {
        ctx.state::<Toasts>(TOASTS).outside = to;
    }
}

/// A menu closing without giving focus back: when where focus goes back to from a toast is in it
/// (`gone`), it's `to` instead, where the menu would have given focus back.
pub(crate) fn menu_closed(ctx: &mut Context, gone: impl FnOnce(&Context, Id) -> bool, to: Option<Id>) {
    let outside = ctx.memory.data.get(&TOASTS).and_then(|d| d.downcast_ref::<Toasts>()).and_then(|t| t.outside);
    if outside.is_some_and(|o| gone(ctx, o)) {
        ctx.state::<Toasts>(TOASTS).outside = to;
    }
}

impl Toasts {
    /// Toasts `gone` (drawn, unless motion is reduced: `still`) slide and fade out where they were.
    fn go(&mut self, gone: Vec<Shown>, still: bool) {
        if still {
            return;
        }
        self.going.extend(gone.into_iter().filter(|s| s.rect != Rect::NOTHING).map(|s| Going { toast: s.toast, rect: s.rect, since: None }));
    }

    /// How many are showing.
    pub fn len(&self) -> usize {
        self.shown.len()
    }
    pub fn is_empty(&self) -> bool {
        self.shown.is_empty()
    }
}

impl Context {
    /// Shows `toast` (drawn by `Ui::show_toasts`), returning its number (to `dismiss_toast`).
    pub fn toast(&mut self, toast: Toast) -> u64 {
        let still = self.theme.reduce_motion;
        let t = self.state::<Toasts>(TOASTS);
        t.next += 1;
        let id = t.next;
        // (A duration that's NaN would never run out: the default's in its place. Infinite stays
        // until closed.)
        let left = if toast.duration.is_nan() { Toast::new("").duration } else { toast.duration };
        t.shown.push(Shown { id, left, toast, born: None, rect: Rect::NOTHING });
        let extra = t.shown.len().saturating_sub(MOST_KEPT);
        if extra > 0 {
            let gone: Vec<Shown> = t.shown.drain(..extra).collect();
            t.go(gone, still);
        }
        id
    }

    /// Takes toast `id` away.
    pub fn dismiss_toast(&mut self, id: u64) {
        let still = self.theme.reduce_motion;
        let t = self.state::<Toasts>(TOASTS);
        let (gone, kept): (Vec<Shown>, Vec<Shown>) = std::mem::take(&mut t.shown).into_iter().partition(|s| s.id == id);
        t.shown = kept;
        t.go(gone, still);
    }

    /// The toasts showing.
    pub fn toasts(&mut self) -> &Toasts {
        self.state::<Toasts>(TOASTS)
    }
}

impl Ui<'_> {
    /// Draws the toasts (`Context::toast`) in the window's bottom right corner, newest at the
    /// bottom, above everything else (an open modal dialog too, their buttons working over it
    /// with the pointer and a screen reader; Tab stays in the dialog, so they aren't Tab stops
    /// while it's open).
    /// Call it once a frame, after the rest of the UI. Each goes
    /// when its time is up, or when closed. Its time counts only while it's drawn: not while
    /// the pointer is on it, it's pushed out with no room, or frames don't draw the toasts.
    pub fn show_toasts(&mut self) {
        let screen = self.ctx.window_rect().unwrap_or(self.max_rect());
        self.show_toasts_in(screen, false);
    }

    /// `show_toasts`, in a corner of `area` rather than the window's: its top right with `top`
    /// (the newest at the top, older ones below it), else its bottom right. An app whose window
    /// has bars of its own along an edge keeps its toasts off their buttons (2026-12-11: a toast
    /// covered Task Proxy's Tools button, in the bar along its window's bottom).
    pub fn show_toasts_in(&mut self, area: Rect, top: bool) {
        let theme = self.theme().clone();
        let now = self.ctx.input.time;
        let pointer = self.ctx.input.pointer;
        let focus = self.ctx.memory.focus;
        let frame_no = self.ctx.memory.frame;
        let t = self.ctx.state::<Toasts>(TOASTS);
        // Where focus is: on a toast drawn last frame, or outside them (kept to go back to)
        let drawn = std::mem::take(&mut t.drawn);
        let on = drawn.iter().position(|id| focus == Some(close_id(*id)));
        // (Focus gone to nothing outside them: nothing to go back to)
        if on.is_none() {
            t.outside = focus;
        }
        // Time counts only for the toasts drawn the frame before this one: frames that didn't
        // draw them showed none (2026-12-03: toasts went without ever being seen)
        let after_drawn = t.last_frame.is_some_and(|f| f.checked_add(1) == Some(frame_no));
        let dt = t.last_time.filter(|_| after_drawn).map_or(0.0, |l| (now - l).max(0.0));
        // (A clock gone back takes when each came back as far, so none slides in again or stays
        // out until the clock catches up)
        let back = t.last_time.map_or(0.0, |l| (l - now).max(0.0));
        t.last_time = Some(now);
        t.last_frame = Some(frame_no);
        for s in &mut t.shown {
            if let Some(born) = &mut s.born {
                *born -= back;
            }
            // (Its time counts from its first frame shown, not the idle time before it came, and
            // only while drawn: not while older ones are pushed out with no room)
            let new = s.born.is_none();
            s.born.get_or_insert(now);
            if !new && s.rect != Rect::NOTHING && !pointer.is_some_and(|p| s.rect.contains(p)) {
                s.left -= dt;
            }
        }
        let (gone, kept): (Vec<Shown>, Vec<Shown>) = std::mem::take(&mut t.shown).into_iter().partition(|s| s.left <= 0.0);
        t.shown = kept;
        t.go(gone, theme.reduce_motion);
        self.toasts_going(&theme, now);
        let t = self.ctx.state::<Toasts>(TOASTS);
        if t.shown.is_empty() {
            refocus(self.ctx, &drawn, on, &[]);
            return;
        }
        let list: Vec<(u64, Toast, f64)> = t.shown.iter().map(|s| (s.id, s.toast.clone(), s.born.unwrap_or(now))).collect();
        // A frame while one slides in, else when the next one's time is up: none meanwhile (2026-12-07: frames were
        // drawn without end while a toast showed)
        let sliding = !theme.reduce_motion && list.iter().any(|(_, _, born)| now - born < SLIDE);
        let next = t.shown.iter().map(|s| s.left).fold(f64::INFINITY, f64::min);
        if sliding {
            self.ctx.output.needs_repaint = true;
        } else if next.is_finite() {
            self.ctx.request_repaint_after(next.max(0.0));
        }
        let screen = area;
        let margin = 16.0;
        let pad = theme.group_padding;
        let w = 320.0f32.min(screen.width() - margin * 2.0).max(120.0);
        let close_w = theme.row_height;
        // Laid out from the bottom up: each one's text wrapped to the width, and no taller than
        // the window, cut short with an ellipsis (a screen reader reads all of it). Older ones
        // with no room left above aren't drawn (2026-12-03: a long error ran past the window's
        // top, its Dismiss out of reach and the pointer kept from what was under it)
        let room = (screen.height() - margin * 2.0 - pad * 2.0).max(close_w);
        let wrap = w - pad * 2.0 - close_w - 4.0;
        // (Only those there's room for are laid out, not every one waiting)
        let mut galleys: Vec<Option<Galley>> = list.iter().map(|_| None).collect();
        // (From the top down instead with `top`, the newest first)
        let mut y = if top { screen.min.y + margin } else { screen.max.y - margin };
        let mut rects = vec![Rect::NOTHING; list.len()];
        for i in (0..list.len()).rev() {
            let galley = fit_lines(self, &list[i].1.text, theme.text_size, wrap, room);
            let h = galley.size.y.max(close_w) + pad * 2.0;
            let no_room = if top { y + h > screen.max.y - margin } else { y - h < screen.min.y + margin };
            if i + 1 < list.len() && no_room {
                break;
            }
            galleys[i] = Some(galley);
            // Sliding in from the right as it comes (not when motion is reduced)
            let p = ((now - list[i].2) / SLIDE).clamp(0.0, 1.0) as f32;
            let slide = if theme.reduce_motion { 0.0 } else { (1.0 - super::animate::ease_out(p)) * SLIDE_BY };
            let at = if top { y } else { y - h };
            rects[i] = Rect::from_min_size(vec2(screen.max.x - margin - w + slide, at), vec2(w, h));
            if top {
                y += h + 8.0;
            } else {
                y -= h + 8.0;
            }
        }
        let all = rects.iter().fold(Rect::NOTHING, |a, r| a.union(r));
        let mut closed = Vec::new();
        // (Over everything, an open modal dialog included, and taking the pointer there)
        self.popup_area_at(TOASTS, all, true, true, |ui| {
            for (i, (id, toast, _)) in list.iter().enumerate() {
                let r = rects[i];
                let Some(galley) = galleys[i].as_ref().filter(|_| r != Rect::NOTHING) else { continue };
                let v = theme.variant(toast.variant);
                let node_id = TOASTS.with(id);
                ui.ctx.painter.rect(LayerId::Popup, Rect::EVERYTHING, r, v.bg, theme.radius);
                ui.ctx.painter.rect(LayerId::Popup, Rect::EVERYTHING, Rect::from_min_size(r.min, vec2(4.0, r.height())), v.border, theme.radius);
                ui.ctx.painter.text(LayerId::Popup, Rect::EVERYTHING, r.min + vec2(pad + 2.0, pad), galley, v.text);
                ui.access_node(node_id, r, Role::Status, &toast.text);
                ui.with_access_parent(node_id, |ui| {
                    let c = Rect::from_min_size(vec2(r.max.x - close_w - pad * 0.5, r.min.y + pad), vec2(close_w, close_w));
                    let cr = ui.interact(c, close_id(*id), Sense::CLICK);
                    if cr.hovered {
                        ui.paint_rect(c, v.border.alpha(0.25), theme.radius);
                        ui.set_cursor_icon(CursorIcon::PointingHand);
                    }
                    let x = ui.layout_text("\u{d7}", theme.heading_size, None);
                    ui.paint_galley(c.center() - x.size * 0.5, &x, v.text);
                    ui.access(&cr, Role::Button, "Dismiss");
                    if cr.clicked {
                        closed.push(*id);
                    }
                });
            }
            ((), all)
        });
        // Each toast keeps the pointer from what's under it, not the gaps between them
        self.ctx.memory.popup_hits.insert(TOASTS, rects.iter().copied().filter(|r| *r != Rect::NOTHING).collect());
        let t = self.ctx.state::<Toasts>(TOASTS);
        for (s, r) in t.shown.iter_mut().zip(rects) {
            s.rect = r;
        }
        let (gone, kept): (Vec<Shown>, Vec<Shown>) = std::mem::take(&mut t.shown).into_iter().partition(|s| closed.contains(&s.id));
        t.shown = kept;
        t.go(gone, theme.reduce_motion);
        t.drawn = t.shown.iter().filter(|s| s.rect != Rect::NOTHING).map(|s| s.id).collect();
        let now = t.drawn.clone();
        refocus(self.ctx, &drawn, on, &now);
    }
}

impl Ui<'_> {
    /// Draws the toasts going, each sliding and fading out where it was (`EXIT`), over everything
    /// and taking nothing; asks for frames until they've gone.
    fn toasts_going(&mut self, theme: &crate::theme::Theme, now: f64) {
        let t = self.ctx.state::<Toasts>(TOASTS);
        for g in &mut t.going {
            g.since.get_or_insert(now);
        }
        // (A clock gone back keeps them where they are)
        let left = |g: &Going| 1.0 - ((now - g.since.unwrap_or(now)).max(0.0) / super::animate::EXIT) as f32;
        t.going.retain(|g| left(g) > 0.0);
        if t.going.is_empty() {
            return;
        }
        let going: Vec<(Toast, Rect, f32)> = t.going.iter().map(|g| (g.toast.clone(), g.rect, super::animate::ease_out(left(g)))).collect();
        self.ctx.output.needs_repaint = true;
        let pad = theme.group_padding;
        let close_w = theme.row_height;
        let all = going.iter().fold(Rect::NOTHING, |a, (_, r, _)| a.union(r));
        self.popup_area_at(TOASTS.with("going"), all, false, true, |ui| {
            for (toast, r, shown) in &going {
                let r = r.translate(vec2((1.0 - shown) * SLIDE_BY, 0.0));
                let v = theme.variant(toast.variant);
                let g = fit_lines(ui, &toast.text, theme.text_size, r.width() - pad * 2.0 - close_w - 4.0, r.height());
                ui.with_opacity(*shown, |ui| {
                    ui.ctx.painter.rect(LayerId::Popup, Rect::EVERYTHING, r, v.bg, theme.radius);
                    ui.ctx.painter.rect(LayerId::Popup, Rect::EVERYTHING, Rect::from_min_size(r.min, vec2(4.0, r.height())), v.border, theme.radius);
                    ui.ctx.painter.text(LayerId::Popup, Rect::EVERYTHING, r.min + vec2(pad + 2.0, pad), &g, v.text);
                });
            }
            ((), all)
        });
    }
}

/// `text` laid out wrapped to `wrap` points, as many of its lines as fit in `room` points (at
/// least one), the last of them ending with an ellipsis when it's cut short.
fn fit_lines(ui: &mut Ui, text: &str, size: f32, wrap: f32, room: f32) -> Galley {
    let g = ui.layout_text(text, size, Some(wrap));
    let fit = g.rows.iter().take_while(|r| r.y + r.height <= room + 0.5).count().max(1);
    let Some(cut) = g.rows.get(fit).map(|r| r.char_start) else { return g };
    let mut kept: String = text.chars().take(cut).collect();
    loop {
        let shown = format!("{}\u{2026}", kept.trim_end());
        let g = ui.layout_text(&shown, size, Some(wrap));
        if g.rows.len() <= fit || kept.is_empty() {
            return g;
        }
        // (Back a word, or a character in a word longer than a line, for the ellipsis to fit)
        let t = kept.trim_end();
        match t.rfind(char::is_whitespace).filter(|&i| i > 0) {
            Some(i) => kept.truncate(i),
            None => {
                kept = t.to_string();
                kept.pop();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::Harness;
    use crate::input::Key;

    fn app(ui: &mut Ui) {
        if ui.button("Save").clicked() {
            ui.ctx().toast(Toast::success("Saved").duration(1.0));
        }
        if ui.button("Fail").clicked() {
            ui.ctx().toast(Toast::error("Couldn't save"));
        }
        ui.show_toasts();
    }

    /// Toasts shown in an area stay inside it, leaving a bar along the window's edge clickable
    /// (2026-12-11: a toast covered Task Proxy's Tools button there): in its bottom corner, or in
    /// its top one with `top`, the newest first and older ones under it.
    #[test]
    fn toasts_shown_in_an_area_stay_inside_it_at_its_top_or_bottom() {
        for top in [false, true] {
            let mut h = Harness::new_state(
                move |ui, n: &mut u32| {
                    let bar = Rect::from_min_max(vec2(0.0, 540.0), vec2(800.0, 600.0));
                    let r = ui.interact(bar, ui.make_id("bar"), Sense::CLICK);
                    ui.access(&r, Role::Button, "Bar");
                    if r.clicked {
                        *n += 1;
                    }
                    ui.show_toasts_in(Rect::from_min_max(vec2(0.0, 60.0), vec2(800.0, 540.0)), top);
                },
                0,
            );
            h.set_size(vec2(800.0, 600.0));
            h.ctx().toast(Toast::new("Saved"));
            h.ctx().toast(Toast::new("Copied"));
            h.steps(30);
            let (older, newer) = (h.get(Role::Status, "Saved").rect, h.get(Role::Status, "Copied").rect);
            for toast in [older, newer] {
                assert!(toast.min.y >= 60.0 && toast.max.y <= 540.0 && toast.max.x <= 800.0, "{top}: {toast:?}");
            }
            if top {
                assert!(newer.max.y <= older.min.y, "the newest at the top");
                assert!(newer.min.y < 300.0, "in the top half");
            } else {
                assert!(newer.min.y >= older.max.y, "the newest at the bottom");
                assert!(newer.min.y > 300.0, "in the bottom half");
            }
            h.click(Role::Button, "Bar").step();
            assert_eq!(*h.state(), 1, "the bar takes the click");
        }
    }

    /// Toasts made again and again while none is drawn (the same failure reported while the window isn't) are
    /// kept only up to a number, the oldest going: the newest shows, and the rest don't wait for days.
    #[test]
    fn toasts_made_without_end_keep_only_the_newest() {
        let mut h = Harness::new(|ui| ui.show_toasts());
        for i in 0..super::MOST_KEPT + 50 {
            h.ctx().toast(Toast::new(format!("Failed {i}")));
        }
        assert_eq!(h.ctx().toasts().len(), super::MOST_KEPT);
        h.step();
        let newest = format!("Failed {}", super::MOST_KEPT + 49);
        assert!(h.query(Role::Status, &newest).is_some(), "the newest shows");
        assert!(h.query(Role::Status, "Failed 0").is_none(), "the oldest went");
    }

    /// Once in, a toast asks for no frames until its time is up; closed, it slides out taking no
    /// clicks (what's under it takes them at once), asking for frames only until it's gone.
    #[test]
    fn a_toast_asks_for_frames_only_while_it_moves() {
        let mut h = Harness::new_state(
            |ui, n: &mut u32| {
                let behind = Rect::from_min_max(vec2(400.0, 300.0), vec2(800.0, 600.0));
                let r = ui.interact(behind, ui.make_id("behind"), Sense::CLICK);
                ui.access(&r, Role::Button, "Behind");
                if r.clicked {
                    *n += 1;
                }
                ui.show_toasts();
            },
            0,
        );
        h.ctx().toast(Toast::new("Saved").duration(30.0));
        h.step();
        assert!(h.output().needs_repaint, "sliding in");
        h.steps((SLIDE * 60.0) as usize + 2);
        assert!(!h.output().needs_repaint, "in, and still");
        let wait = h.output().repaint_after.expect("a frame when its time is up");
        assert!(wait > 25.0 && wait <= 30.0, "{wait}");
        let toast = h.get(Role::Status, "Saved").rect;
        h.ctx().dismiss_toast(1);
        h.step();
        assert!(h.query(Role::Status, "Saved").is_none(), "gone for a screen reader at once");
        assert!(h.output().needs_repaint, "sliding out");
        h.click_at(toast.center());
        assert_eq!(*h.state(), 1, "what's under it took the click");
        // (The pointer off what it clicked, where no tooltip waits)
        h.hover_at(vec2(10.0, 10.0));
        h.steps((super::super::animate::EXIT * 60.0) as usize + 2);
        assert!(!h.output().needs_repaint, "gone");
        assert!(h.output().repaint_after.is_none());
    }

    #[test]
    fn a_toast_shows_then_goes_when_its_time_is_up() {
        let mut h = Harness::new(app);
        h.click(Role::Button, "Save");
        h.get(Role::Status, "Saved");
        h.wait_for(|t| t.find(Role::Status, "Saved").is_none()).unwrap();
        assert!(h.ctx().toasts().is_empty());
    }

    #[test]
    fn toasts_stack_and_wait_while_the_pointer_is_on_them_and_can_be_closed() {
        let mut h = Harness::new(app);
        h.click(Role::Button, "Fail");
        h.click(Role::Button, "Save");
        let statuses: Vec<String> = h.all(Role::Status).into_iter().map(|n| n.label).collect();
        assert_eq!(statuses, ["Couldn't save", "Saved"], "oldest first");
        // On it, it stays past its time
        h.hover(Role::Status, "Saved");
        h.steps(120);
        h.get(Role::Status, "Saved");
        let saved = h.get(Role::Status, "Saved").id;
        let dismiss = h.tree().descendants(saved).into_iter().find(|n| n.role == Role::Button).unwrap().rect.center();
        h.click_at(dismiss);
        assert!(h.query(Role::Status, "Saved").is_none());
        h.get(Role::Status, "Couldn't save");
        h.ctx().dismiss_toast(1);
        h.step();
        assert!(h.all(Role::Status).is_empty());
    }

    #[test]
    fn a_click_in_the_gap_between_toasts_reaches_what_is_under_it() {
        let mut h = Harness::new_state(
            |ui, n: &mut u32| {
                if ui.button("Save").clicked() {
                    ui.ctx().toast(Toast::success("Saved").duration(60.0));
                }
                // A button filling the window's bottom right, under the toasts
                let behind = Rect::from_min_max(vec2(400.0, 300.0), vec2(800.0, 600.0));
                let r = ui.interact(behind, ui.make_id("behind"), Sense::CLICK);
                ui.access(&r, Role::Button, "Behind");
                if r.clicked {
                    *n += 1;
                }
                ui.show_toasts();
            },
            0,
        );
        h.click(Role::Button, "Save");
        h.click(Role::Button, "Save");
        let toasts: Vec<Rect> = h.all(Role::Status).into_iter().map(|n| n.rect).collect();
        assert_eq!(toasts.len(), 2);
        // On a toast, the click is the toast's
        h.click_at(toasts[1].center());
        assert_eq!(*h.state(), 0);
        // Between them, it's what's under them
        let gap = vec2(toasts[0].center().x, (toasts[0].max.y + toasts[1].min.y) * 0.5);
        assert!(!toasts.iter().any(|r| r.contains(gap)), "a gap between them");
        h.click_at(gap);
        assert_eq!(*h.state(), 1);
    }

    #[test]
    fn a_toast_first_shown_on_a_frame_whose_time_is_not_a_number_can_be_closed() {
        let mut ctx = Context::new();
        let frame = |ctx: &mut Context, time: f64, pointer: Option<crate::geom::Vec2>, primary: crate::input::ButtonState| {
            ctx.begin_frame(crate::input::UiInput { time, pointer, primary, ..Default::default() });
            {
                let mut ui = ctx.ui(Rect::from_min_size(vec2(0.0, 0.0), vec2(800.0, 600.0)), "t");
                ui.show_toasts();
            }
            ctx.end_frame()
        };
        let up = crate::input::ButtonState::default();
        frame(&mut ctx, 1.0, None, up);
        ctx.toast(Toast::new("Built").duration(60.0));
        frame(&mut ctx, f64::NAN, None, up);
        let out = frame(&mut ctx, 2.0, None, up);
        out.access.find(Role::Status, "Built").unwrap();
        let close = out.access.find(Role::Button, "Dismiss").unwrap().rect.center();
        frame(&mut ctx, 2.1, Some(close), up);
        frame(&mut ctx, 2.2, Some(close), crate::input::ButtonState { down: true, pressed: true, released: false });
        frame(&mut ctx, 2.3, Some(close), crate::input::ButtonState { down: false, pressed: false, released: true });
        assert!(ctx.toasts().is_empty(), "closed");
    }

    #[test]
    fn toasts_stay_over_a_modal_dialog_and_work_there() {
        // (Toasts drawn after the dialog, as their docs say, and before it)
        for toasts_first in [false, true] {
            let mut h = Harness::new_state(
                move |ui, ok: &mut u32| {
                    if toasts_first {
                        ui.show_toasts();
                    }
                    let mut open = true;
                    ui.dialog(&mut open, "Export", |ui| {
                        ui.add_space(150.0);
                        let style = ui.theme().button;
                        if ui.button_with("OK", &style, Some(f32::INFINITY)).clicked {
                            *ok += 1;
                        }
                    });
                    if !toasts_first {
                        ui.show_toasts();
                    }
                },
                0,
            );
            h.set_size(vec2(400.0, 260.0));
            h.ctx().set_separate_popups(true);
            h.ctx().toast(Toast::new("Exporting").duration(f64::INFINITY));
            h.steps(2);
            let dialog = h.get(Role::Dialog, "Export").id;
            let painted: Vec<Id> = h.output().popups.iter().map(|p| p.id).collect();
            assert_eq!(painted, [dialog, TOASTS], "the toast is drawn over the dialog (toasts first {toasts_first})");
            let (ok, toast) = (h.get(Role::Button, "OK").rect, h.get(Role::Status, "Exporting").rect);
            let under = ok.intersect(&toast);
            assert!(under.is_positive(), "OK {ok:?} is partly under the toast {toast:?}");
            // Under the toast, the click is the toast's; beside it, OK's
            h.click_at(under.center());
            assert_eq!(*h.state(), 0, "toasts first {toasts_first}");
            h.click_at(vec2(ok.min.x + 4.0, ok.center().y));
            assert_eq!(*h.state(), 1, "toasts first {toasts_first}");
            // Its close button works over the dialog
            h.click(Role::Button, "Dismiss");
            assert!(h.ctx().toasts().is_empty(), "closed (toasts first {toasts_first})");
        }
    }

    #[test]
    fn a_screen_reader_can_close_a_toast_over_a_modal_dialog_but_not_reach_what_is_behind() {
        use crate::access::AccessAction;
        use crate::input::Key;
        let mut h = Harness::new_state(
            |ui, behind: &mut u32| {
                if ui.button("Behind").clicked {
                    *behind += 1;
                }
                let mut open = true;
                ui.dialog(&mut open, "Export", |ui| {
                    ui.button("OK");
                });
                ui.show_toasts();
            },
            0,
        );
        h.ctx().toast(Toast::new("Exporting").duration(f64::INFINITY));
        h.steps(2);
        // Tab stays in the dialog: the toast's Dismiss isn't a stop while it's open
        for _ in 0..3 {
            h.press(Key::Tab);
            assert_ne!(h.focused().map(|n| n.label), Some("Dismiss".to_string()));
        }
        h.request(Role::Button, "Behind", AccessAction::Click);
        h.step();
        assert_eq!(*h.state(), 0, "behind the modal dialog");
        h.request(Role::Button, "Dismiss", AccessAction::Click);
        h.step();
        assert!(h.ctx().toasts().is_empty(), "closed by a screen reader");
    }

    #[test]
    fn a_toast_made_after_a_long_idle_still_shows_its_whole_time() {
        let mut ctx = Context::new();
        let frame = |ctx: &mut Context, time: f64| {
            ctx.begin_frame(crate::input::UiInput { time, ..Default::default() });
            {
                let mut ui = ctx.ui(Rect::from_min_size(vec2(0.0, 0.0), vec2(800.0, 600.0)), "t");
                ui.show_toasts();
            }
            ctx.end_frame();
        };
        frame(&mut ctx, 0.0);
        // Nothing drawn for a minute, then a toast and the frame that shows it
        ctx.toast(Toast::new("Built").duration(1.0));
        frame(&mut ctx, 60.0);
        assert_eq!(ctx.toasts().len(), 1, "shown");
        frame(&mut ctx, 60.5);
        assert_eq!(ctx.toasts().len(), 1, "half its time left");
        frame(&mut ctx, 61.1);
        assert!(ctx.toasts().is_empty());
    }

    /// A toast counts down only while it's drawn: one with no room (pushed out by a long one)
    /// or in frames that didn't draw the toasts keeps its time, and isn't charged for the time
    /// before it's drawn again (2026-12-03: toasts went without ever being seen).
    #[test]
    fn a_toast_counts_down_only_while_it_is_drawn() {
        let mut ctx = Context::new();
        let frame = |ctx: &mut Context, time: f64, toasts: bool| {
            ctx.begin_frame(crate::input::UiInput { time, ..Default::default() });
            {
                let mut ui = ctx.ui(Rect::from_min_size(vec2(0.0, 0.0), vec2(400.0, 300.0)), "t");
                if toasts {
                    ui.show_toasts();
                }
            }
            ctx.end_frame();
        };
        ctx.toast(Toast::new("old").duration(1.0));
        frame(&mut ctx, 0.0, true);
        let long = ctx.toast(Toast::new(long_error()).duration(f64::INFINITY));
        // Pushed out by the long one for five seconds: it keeps its time
        for time in [0.1, 1.0, 2.0, 5.0] {
            frame(&mut ctx, time, true);
        }
        assert_eq!(ctx.toasts().len(), 2, "not drawn: still to be seen");
        ctx.dismiss_toast(long);
        frame(&mut ctx, 5.1, true);
        frame(&mut ctx, 5.5, true);
        assert_eq!(ctx.toasts().len(), 1, "drawn again with the time it had left");
        // Frames that don't draw the toasts don't count either
        for time in [6.0, 9.0] {
            frame(&mut ctx, time, false);
        }
        frame(&mut ctx, 9.1, true);
        assert_eq!(ctx.toasts().len(), 1, "not drawn in the frames between");
        frame(&mut ctx, 9.6, true);
        assert!(ctx.toasts().is_empty(), "its time is up once it's been seen for it");
    }

    /// A clock gone back (a host's clock reset) doesn't slide a toast that came in out again
    /// until the clock catches up.
    #[test]
    fn a_toast_stays_in_place_when_the_clock_goes_back() {
        let mut ctx = Context::new();
        let frame = |ctx: &mut Context, time: f64| {
            ctx.begin_frame(crate::input::UiInput { time, ..Default::default() });
            {
                let mut ui = ctx.ui(Rect::from_min_size(vec2(0.0, 0.0), vec2(800.0, 600.0)), "t");
                ui.show_toasts();
            }
            ctx.end_frame().access.find(Role::Status, "Built").map(|n| n.rect)
        };
        ctx.toast(Toast::new("Built").duration(60.0));
        frame(&mut ctx, 100.0);
        let settled = frame(&mut ctx, 101.0).expect("shown");
        assert_eq!(frame(&mut ctx, 1.0), Some(settled), "where it was");
        assert_eq!(frame(&mut ctx, 1.05), Some(settled));
    }

    #[test]
    fn a_toast_whose_duration_is_not_a_number_still_goes() {
        let mut ctx = Context::new();
        let frame = |ctx: &mut Context, time: f64| {
            ctx.begin_frame(crate::input::UiInput { time, ..Default::default() });
            {
                let mut ui = ctx.ui(Rect::from_min_size(vec2(0.0, 0.0), vec2(800.0, 600.0)), "t");
                ui.show_toasts();
            }
            ctx.end_frame();
        };
        ctx.toast(Toast::new("Built").duration(f64::NAN));
        frame(&mut ctx, 0.0);
        assert_eq!(ctx.toasts().len(), 1, "shown");
        frame(&mut ctx, 60.0);
        assert!(ctx.toasts().is_empty(), "gone after the default time");
    }

    #[test]
    fn a_toast_going_while_its_dismiss_has_focus_moves_focus_on() {
        // (2026-12-03 review: focus went to nothing when the toast it was on went)
        use crate::input::Key;
        fn app(ui: &mut Ui) {
            ui.button("A");
            ui.button("B");
            ui.show_toasts();
        }
        let label = |h: &Harness<()>| h.focused().map(|n| (n.role, n.label, n.parent.and_then(|p| h.tree().get(p)).map(|p| p.label.clone())));
        let mut h = Harness::new(app);
        h.ctx().toast(Toast::new("one").duration(f64::INFINITY));
        h.ctx().toast(Toast::new("two").duration(f64::INFINITY));
        h.steps(2);
        h.focus(Role::Button, "B");
        h.press(Key::Tab);
        assert_eq!(label(&h), Some((Role::Button, "Dismiss".into(), Some("one".into()))));
        // Dismissed from the keyboard: the next toast's Dismiss
        h.press(Key::Enter);
        h.steps(3);
        assert_eq!(h.ctx().toasts().len(), 1);
        assert_eq!(label(&h), Some((Role::Button, "Dismiss".into(), Some("two".into()))));
        // The last one: back to where focus was before the toasts
        h.press(Key::Enter);
        h.steps(3);
        assert!(h.ctx().toasts().is_empty());
        assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("B"));
        // A toast whose time runs out while its Dismiss has focus, and one the app takes away
        let mut h = Harness::new(app);
        h.ctx().toast(Toast::new("short").duration(0.5));
        let long = h.ctx().toast(Toast::new("long").duration(f64::INFINITY));
        h.steps(2);
        h.focus(Role::Button, "A");
        h.press(Key::Tab).press(Key::Tab);
        assert_eq!(label(&h), Some((Role::Button, "Dismiss".into(), Some("short".into()))));
        h.wait_for(|t| t.find(Role::Status, "short").is_none()).unwrap();
        assert_eq!(label(&h), Some((Role::Button, "Dismiss".into(), Some("long".into()))));
        h.ctx().dismiss_toast(long);
        h.steps(3);
        assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("B"), "the last focus outside the toasts, Tab passed through B");
    }

    /// Whether `r` is all in the 400 by 300 window (seen, not past an edge).
    fn in_window(r: Rect) -> bool {
        r.min.x >= -0.5 && r.min.y >= -0.5 && r.max.x <= 400.5 && r.max.y <= 300.5
    }

    fn long_error() -> String {
        "error: cannot read path/to/some/file.txt ".repeat(60)
    }

    /// A toast taller than the window is cut short to fit in it: its Dismiss can be reached, a
    /// screen reader still reads all of it, and only the toast keeps the pointer from what's
    /// under it, not everything above it.
    #[test]
    fn a_toast_taller_than_the_window_is_kept_in_it() {
        let mut h = Harness::new_state(
            |ui, n: &mut u32| {
                // (Above where a toast may go, at the window's top right)
                let r = ui.interact(Rect::from_min_size(vec2(300.0, 0.0), vec2(100.0, 12.0)), ui.make_id("above"), Sense::CLICK);
                ui.access(&r, Role::Button, "Above");
                if r.clicked {
                    *n += 1;
                }
                ui.show_toasts();
            },
            0,
        );
        h.set_size(vec2(400.0, 300.0));
        h.ctx().toast(Toast::error(long_error()));
        h.steps(30);
        let toast = h.get(Role::Status, &long_error());
        assert!(in_window(toast.rect), "{:?}", toast.rect);
        let dismiss = h.get(Role::Button, "Dismiss");
        assert!(in_window(dismiss.rect), "{:?}", dismiss.rect);
        h.click(Role::Button, "Above");
        assert_eq!(*h.state(), 1, "what's above it takes the click");
        h.click(Role::Button, "Dismiss");
        assert!(h.ctx().toasts().is_empty());
    }

    /// Toasts stack only as far as the window's top: older ones with no room aren't drawn (nor
    /// keep the pointer from anything), and focus on one's Dismiss moves to one drawn.
    #[test]
    fn older_toasts_with_no_room_left_are_not_drawn_and_give_up_focus() {
        let mut h = Harness::new(|ui| {
            ui.button("A");
            ui.show_toasts();
        });
        h.set_size(vec2(400.0, 300.0));
        h.ctx().toast(Toast::new("old").duration(f64::INFINITY));
        h.steps(2);
        h.focus(Role::Button, "A");
        h.press(Key::Tab);
        assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("Dismiss"));
        h.ctx().toast(Toast::new(long_error()).duration(f64::INFINITY));
        // (Once it's slid in)
        h.steps(30);
        assert!(h.query(Role::Status, "old").is_none(), "no room for it");
        assert_eq!(h.all(Role::Status).len(), 1);
        let f = h.focused().unwrap();
        assert_eq!(f.label, "Dismiss");
        assert_eq!(h.tree().get(f.parent.unwrap()).unwrap().label, long_error(), "on the toast drawn");
        assert!(h.all(Role::Status).iter().all(|t| in_window(t.rect)));
        // Room again once the long one goes: the old one is back
        h.press(Key::Enter);
        h.steps(3);
        h.get(Role::Status, "old");
    }

    /// Focus going back to where it was before the toasts, as the one it was on goes, is
    /// scrolled into view, so the keys reach it (2026-12-03: the window shrank meanwhile, and
    /// Enter on the button focus went back to, out of view, did nothing).
    #[test]
    fn focus_going_back_from_a_toast_that_went_is_scrolled_into_view() {
        fn page(ui: &mut Ui, presses: &mut usize) {
            ui.scroll_area("page", f32::INFINITY, |ui| {
                for i in 0..30 {
                    if ui.button(&format!("b{i}")).clicked() {
                        *presses += 1;
                    }
                }
            });
            ui.show_toasts();
        }
        let mut h = Harness::new_state(page, 0usize);
        h.set_size(crate::vec2(400.0, 600.0));
        let toast = h.ctx().toast(Toast::new("one").duration(f64::INFINITY));
        h.steps(2);
        h.focus(Role::Button, "b12");
        h.focus(Role::Button, "Dismiss");
        h.set_size(crate::vec2(400.0, 200.0));
        h.steps(2);
        h.ctx().dismiss_toast(toast);
        h.steps(3);
        assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("b12"));
        assert!(!h.get(Role::Button, "b12").offscreen, "in view");
        h.press(Key::Enter);
        h.steps(2);
        assert_eq!(*h.state(), 1, "Enter pressed it");
    }

    #[derive(Default)]
    struct Find {
        open: bool,
        text: String,
        gone: bool,
    }

    fn find_app(ui: &mut Ui, s: &mut Find) {
        if ui.button("Open").clicked() {
            s.open = true;
        }
        ui.button("Other");
        if !s.gone {
            ui.button("Gone");
        }
        crate::widgets::Dialog::new("Find").modal(false).show(ui, &mut s.open, |ui| {
            ui.text_edit(&mut s.text, "Find what");
        });
        ui.show_toasts();
    }

    /// The Dismiss of a toast, focused from a field in a dialog the app closed meanwhile, gives
    /// focus to what the dialog gave it back to, not to the field gone with it.
    #[test]
    fn a_dismiss_gives_focus_back_past_a_dialog_closed_meanwhile() {
        let mut h = Harness::new_state(find_app, Find::default());
        h.set_size(vec2(600.0, 400.0));
        h.steps(2);
        h.focus(Role::Button, "Open");
        h.press(Key::Enter);
        h.steps(3);
        assert_eq!(h.focused().map(|n| n.label), Some("Find what".to_string()), "the dialog's field");
        h.ctx().toast(Toast::new("hi").duration(f64::INFINITY));
        h.steps(2);
        h.focus(Role::Button, "Dismiss");
        h.steps(2);
        h.state_mut().open = false;
        h.steps(2);
        h.press(Key::Enter);
        h.steps(4);
        assert!(h.query(Role::Status, "hi").is_none(), "dismissed");
        assert_eq!(h.focused().map(|n| n.label), Some("Open".to_string()));
    }

    /// The Dismiss of a toast, focused from a widget gone since, gives focus to nothing rather
    /// than to that widget.
    #[test]
    fn a_dismiss_gives_no_focus_to_a_widget_gone_since() {
        let mut h = Harness::new_state(find_app, Find::default());
        h.steps(2);
        h.focus(Role::Button, "Gone");
        h.steps(2);
        h.ctx().toast(Toast::new("hi").duration(f64::INFINITY));
        h.steps(2);
        h.focus(Role::Button, "Dismiss");
        h.steps(2);
        h.state_mut().gone = true;
        h.steps(2);
        // (Checked on the frame it's dismissed: focus on a widget not drawn is dropped later)
        h.press(Key::Enter);
        assert!(h.query(Role::Status, "hi").is_none(), "dismissed");
        assert_eq!(h.ctx().memory.focus, None);
    }

    /// Focus that left a widget for nothing isn't given back to it when a toast's Dismiss goes.
    #[test]
    fn a_dismiss_gives_no_focus_to_a_widget_left_for_nothing() {
        let mut h = Harness::new_state(find_app, Find::default());
        h.steps(2);
        h.focus(Role::Button, "Other");
        h.steps(2);
        h.ctx().memory.set_focus(None);
        h.steps(2);
        h.ctx().toast(Toast::new("hi").duration(f64::INFINITY));
        h.steps(2);
        h.focus(Role::Button, "Dismiss");
        h.steps(2);
        h.press(Key::Enter);
        h.steps(2);
        assert!(h.query(Role::Status, "hi").is_none(), "dismissed");
        assert_eq!(h.ctx().memory.focus, None);
    }
}
