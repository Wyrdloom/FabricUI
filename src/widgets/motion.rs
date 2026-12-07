//! Things floating over the window coming and going as a desktop's windows do: a menu, a
//! dropdown's list, a tooltip or a dialog grows and fades in from where it came from (its field,
//! the pointer, the window's middle) as it opens, and shrinks and fades back out there as it
//! closes, eased out coming (`ENTER`) and in going (`EXIT`). A drawer slides in from its edge.
//!
//! A popup area asks for its motion as it's drawn (`Ui::area_motion`); the frame's end moves it.
//! One no longer drawn (closed) is drawn as it was last drawn until it has gone, taking no
//! pointer, no keys and no screen reader's notice: only what's open does. With reduced motion
//! (`Theme::reduce_motion`) nothing moves, and no frame is asked for. A frame is asked for only
//! while something moves.

use super::animate::{ENTER, EXIT, ease_out};
use crate::context::{Context, Id};
use crate::geom::{Rect, Vec2};
use crate::paint::Quad;
use crate::ui::Ui;
use std::collections::HashMap;

/// Where the motions are kept, in the context's memory.
const MOTIONS: Id = Id(0x00fa_b51c_3071_0001);

/// How far something floating has shrunk as it starts to come, or when it has gone.
const GROW_FROM: f32 = 0.92;

/// How something floating comes and goes: from `scale` of its size about `origin`, moved by
/// `shift`, and transparent, to itself.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Motion {
    pub origin: Vec2,
    pub scale: f32,
    pub shift: Vec2,
}

impl Motion {
    /// Growing from `origin` (where it came from: the field a list opens from, the pointer a menu
    /// opens at, a dialog's middle) and fading in.
    pub fn grow(origin: Vec2) -> Motion {
        Motion { origin, scale: GROW_FROM, shift: Vec2::ZERO }
    }

    /// Sliding in by `shift` (from where it is moved by it: a drawer from its edge, its width
    /// out) and fading in.
    pub fn slide(shift: Vec2) -> Motion {
        Motion { origin: Vec2::ZERO, scale: 1.0, shift }
    }

    /// From `scale` of its size, not `grow`'s.
    pub fn from_scale(mut self, scale: f32) -> Motion {
        self.scale = scale;
        self
    }

    /// Its opacity, scale and shift `shown` (eased, 0 to 1) of the way in.
    pub fn at(&self, shown: f32) -> (f32, f32, Vec2) {
        let shown = if shown.is_nan() { 1.0 } else { shown.clamp(0.0, 1.0) };
        let gone = 1.0 - shown;
        (shown, 1.0 - (1.0 - self.scale) * gone, self.shift * gone)
    }
}

/// A popup area moving, or open and still: how far in it is (0 to 1, at a steady pace), and what
/// it drew last, to be drawn while it goes.
struct Moving {
    at: f32,
    time: f64,
    /// The frame it was last drawn in, and whether it's going (not drawn since).
    frame: u64,
    closing: bool,
    look: Motion,
    /// Its quads from this one on move; those before (a modal dialog's backdrop) only fade.
    from: usize,
    rect: Rect,
    tooltip: bool,
    top: bool,
    scope: Option<Id>,
    drawn: Vec<(Rect, Quad)>,
}

#[derive(Default)]
struct Motions {
    /// The popup areas drawn this frame that asked to move: their index, look and first quad
    /// that moves.
    asked: Vec<(usize, Motion, usize)>,
    moving: HashMap<Id, Moving>,
}

/// Popup area `index` (drawn this frame) comes and goes with `look`, its quads from `from` on
/// moving and those before only fading.
pub(crate) fn ask(ctx: &mut Context, index: usize, look: Motion, from: usize) {
    if ctx.theme.reduce_motion {
        return;
    }
    ctx.state::<Motions>(MOTIONS).asked.push((index, look, from));
}

/// At the frame's end, once its popups are drawn: those that asked move on toward shown, and
/// those that were drawn and no longer are move on toward gone, drawn as they last were.
pub(crate) fn end_frame(ctx: &mut Context) {
    let mut m = std::mem::take(ctx.state::<Motions>(MOTIONS));
    let asked = std::mem::take(&mut m.asked);
    if ctx.theme.reduce_motion {
        m.moving.clear();
        *ctx.state::<Motions>(MOTIONS) = m;
        return;
    }
    let (now, frame) = (ctx.input.time, ctx.memory.frame);
    let mut moves = false;
    for (index, look, from) in asked {
        let Some((id, rect, tooltip, top, scope)) = ctx.painter.area_info(index) else { continue };
        // (Opened now: from nothing. Drawn last frame, or going and opened again: on from where it was)
        let st = m.moving.entry(id).or_insert_with(|| Moving {
            at: 0.0,
            time: now,
            frame,
            closing: false,
            look,
            from,
            rect,
            tooltip,
            top,
            scope,
            drawn: Vec::new(),
        });
        // (A clock gone back moves it on by nothing)
        let dt = (now - st.time).max(0.0);
        st.at = (st.at + (dt / ENTER) as f32).min(1.0);
        st.time = now;
        st.frame = frame;
        st.closing = false;
        st.look = look;
        st.from = from.min(ctx.painter.area_len(index));
        (st.rect, st.tooltip, st.top, st.scope) = (rect, tooltip, top, scope);
        ctx.painter.area_drawn(index, &mut st.drawn);
        if st.at < 1.0 {
            let (opacity, scale, shift) = look.at(ease_out(st.at));
            ctx.painter.transform_area(index, st.from, look.origin, opacity, scale, shift);
            moves = true;
        }
    }
    let painter = &mut ctx.painter;
    m.moving.retain(|id, st| {
        if st.frame == frame {
            return true;
        }
        // Gone this frame: from where it was (the time since it was last drawn, maybe long ago, isn't its going's)
        let dt = if st.closing { (now - st.time).max(0.0) } else { 0.0 };
        st.closing = true;
        st.time = now;
        st.at -= (dt / EXIT) as f32;
        if st.at <= 0.0 {
            return false;
        }
        // Drawn as it last was, taking nothing: no pointer (it's not among the popups' rects), keys or screen reader
        let i = painter.begin_area(*id, st.tooltip);
        painter.set_area_scope(i, st.scope);
        if st.top {
            painter.set_area_top(i);
        }
        painter.redraw_area(i, &st.drawn);
        painter.end_area(i, st.rect);
        let (opacity, scale, shift) = st.look.at(ease_out(st.at));
        painter.transform_area(i, st.from, st.look.origin, opacity, scale, shift);
        moves = true;
        true
    });
    if moves {
        ctx.output.needs_repaint = true;
    }
    *ctx.state::<Motions>(MOTIONS) = m;
}

impl Ui<'_> {
    /// In a popup area being drawn (`floating_area`, `floating_parts`): it comes with `look` as
    /// it opens (first drawn, or drawn again after it wasn't), and goes the same way back once
    /// it's no longer drawn, as it was last drawn, taking no input meanwhile. Call it once its
    /// content is drawn, outside any popup opened in it. Elsewhere it does nothing.
    pub fn area_motion(&mut self, look: Motion) {
        self.area_motion_from(look, 0);
    }

    /// `area_motion`, only what the area drew from its `from`th quad on moving: what it drew
    /// before only fades (a modal dialog's backdrop, under its box growing).
    pub(crate) fn area_motion_from(&mut self, look: Motion, from: usize) {
        if let Some((index, _)) = self.ctx.painter.current_area() {
            ask(self.ctx, index, look, from);
        }
    }

    /// Runs `f`, drawing what it draws in this UI's layer `shown` (eased, 0 to 1) of the way in
    /// by `look`: transparent, shrunk and moved by it at 0, as it is at 1. For something whose
    /// coming the app times itself (`animate_bool_timed` with `ENTER` and `EXIT`), drawn
    /// where `area_motion` can't keep it while it goes (an area of its own). Its widgets work
    /// where they are at 1.
    pub fn transformed<R>(&mut self, look: Motion, shown: f32, f: impl FnOnce(&mut Ui) -> R) -> R {
        let layer = self.layer;
        let mark = self.ctx.painter.target_len(layer);
        let out = f(self);
        if shown < 1.0 || shown.is_nan() {
            let (opacity, scale, shift) = look.at(shown);
            self.ctx.painter.transform_target_since(layer, mark, look.origin, opacity, scale, shift);
        }
        out
    }
}

/// Where a popup at `frame` opened from a point `from` (its field's middle, the pointer) grows
/// from: that point, kept in it (a list below its field grows from its top, under the field).
pub(crate) fn origin_in(frame: Rect, from: Vec2) -> Vec2 {
    let clamp = |v: f32, lo: f32, hi: f32| if lo <= hi { v.clamp(lo, hi) } else { (lo + hi) * 0.5 };
    crate::geom::vec2(clamp(from.x, frame.min.x, frame.max.x), clamp(from.y, frame.min.y, frame.max.y))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::access::Role;
    use crate::geom::vec2;
    use crate::harness::Harness;
    use crate::input::Key;

    /// Frames a motion takes at the Harness's sixty a second, and one more.
    fn frames(seconds: f64) -> usize {
        (seconds * 60.0).ceil() as usize + 1
    }

    /// A dropdown above a button its list covers, with how often the button was clicked.
    fn list_over_button(ui: &mut Ui, s: &mut (usize, u32)) {
        ui.combo("Size", &mut s.0, &["Small", "Medium", "Large", "Huge"]);
        let style = ui.theme().button;
        if ui.button_with("Under the list", &style, Some(f32::INFINITY)).clicked {
            s.1 += 1;
        }
    }

    #[test]
    fn a_motion_goes_from_its_look_to_itself() {
        let look = Motion::grow(vec2(10.0, 10.0));
        assert_eq!(look.at(1.0), (1.0, 1.0, Vec2::ZERO));
        let (o, s, _) = look.at(0.0);
        assert_eq!((o, s), (0.0, GROW_FROM));
        let (_, _, d) = Motion::slide(vec2(-100.0, 0.0)).at(0.5);
        assert_eq!(d, vec2(-50.0, 0.0));
        assert_eq!(look.at(f32::NAN).0, 1.0);
    }

    #[test]
    fn a_popup_grows_from_where_it_came_from_kept_in_it() {
        let frame = Rect::from_min_size(vec2(100.0, 50.0), vec2(200.0, 100.0));
        assert_eq!(origin_in(frame, vec2(150.0, 30.0)), vec2(150.0, 50.0), "a list below its field, from its top");
        assert_eq!(origin_in(frame, vec2(500.0, 500.0)), vec2(300.0, 150.0));
    }

    /// Opened, a list asks for frames while it comes and none once it's there.
    #[test]
    fn a_list_opening_asks_for_frames_only_until_it_is_open() {
        let mut h = Harness::new_state(list_over_button, (0usize, 0u32));
        h.step();
        h.click(Role::ComboBox, "Size");
        assert!(h.output().needs_repaint, "coming");
        h.steps(frames(ENTER));
        assert!(h.query(Role::ListBoxOption, "Huge").is_some());
        assert!(!h.output().needs_repaint, "there, and nothing more to draw");
    }

    /// Closed, a list is drawn going for a while, but what's under it takes the pointer at once,
    /// and it isn't a popup taking it; once gone, nothing more is drawn or asked for.
    #[test]
    fn a_list_closed_takes_no_clicks_while_it_goes() {
        let mut h = Harness::new_state(list_over_button, (0usize, 0u32));
        h.ctx().set_separate_popups(true);
        h.step();
        h.click(Role::ComboBox, "Size");
        h.steps(frames(ENTER));
        let list = h.get(Role::ListBox, "Size").id;
        let field = h.get(Role::ComboBox, "Size").rect;
        let button = h.get(Role::Button, "Under the list").rect;
        let at = vec2(field.center().x, button.center().y);
        let option = h.all(Role::ListBoxOption).into_iter().find(|o| o.rect.contains(at)).expect("an option over the button").label;
        h.press(Key::Escape);
        assert!(h.query(Role::ListBoxOption, &option).is_none(), "closed for a screen reader at once");
        assert!(h.output().popups.iter().any(|p| p.id == list), "drawn going");
        assert!(!h.ctx().on_popup(at), "taking no pointer");
        h.click_at(at);
        assert_eq!(*h.state(), (0, 1), "the button under it took the click, the list picked nothing");
        h.steps(frames(EXIT));
        assert!(h.output().popups.iter().all(|p| p.id != list), "gone");
        assert!(!h.output().needs_repaint, "and nothing more to draw");
    }

    /// Opened again while it goes, it comes back from where it was, not from nothing.
    #[test]
    fn a_list_opened_again_while_going_comes_back_from_where_it_was() {
        let mut h = Harness::new_state(list_over_button, (0usize, 0u32));
        h.step();
        h.click(Role::ComboBox, "Size");
        h.steps(frames(ENTER));
        h.press(Key::Escape);
        h.click(Role::ComboBox, "Size");
        let list = h.get(Role::ListBox, "Size").id;
        let at = h.ctx().state::<Motions>(MOTIONS).moving.get(&list).map(|m| m.at).unwrap();
        assert!(at > 0.5, "most of the way still: {at}");
    }

    /// With reduced motion a list opens and closes at once, asking for no frames.
    #[test]
    fn with_reduced_motion_popups_open_and_close_at_once() {
        let mut h = Harness::new_state(list_over_button, (0usize, 0u32));
        h.ctx().theme.reduce_motion = true;
        h.ctx().set_separate_popups(true);
        h.step();
        h.click(Role::ComboBox, "Size");
        assert!(!h.output().needs_repaint, "no frames asked for");
        assert_eq!(h.output().popups.len(), 1);
        h.press(Key::Escape);
        assert!(h.output().popups.is_empty(), "gone at once");
        assert!(!h.output().needs_repaint);
    }

    /// A dialog closed goes over what's behind it, but its backdrop no longer keeps the pointer
    /// from it.
    #[test]
    fn a_dialog_closing_lets_what_is_behind_it_be_clicked_at_once() {
        let mut h = Harness::new_state(
            |ui, s: &mut (bool, u32)| {
                if ui.button("Behind").clicked() {
                    s.1 += 1;
                }
                ui.dialog(&mut s.0, "Ask", |ui| ui.label("Something"));
            },
            (true, 0u32),
        );
        h.step();
        h.steps(frames(ENTER));
        let behind = h.get(Role::Button, "Behind").rect.center();
        h.click_at(behind);
        assert_eq!(h.state().1, 0, "kept from it while the dialog is open");
        h.press(Key::Escape);
        assert!(!h.state().0, "closed");
        assert!(h.output().needs_repaint, "going");
        h.click_at(behind);
        assert_eq!(h.state().1, 1, "clicked as the dialog goes");
        h.steps(frames(EXIT));
        assert!(!h.output().needs_repaint);
    }

    /// A floating area asking for a motion slides in, and out once it's no longer drawn, with
    /// frames asked for only meanwhile.
    #[test]
    fn a_floating_area_slides_in_and_out() {
        let mut h = Harness::new_state(
            |ui, open: &mut bool| {
                if *open {
                    let r = Rect::from_min_size(vec2(0.0, 0.0), vec2(200.0, 400.0));
                    ui.floating_area("drawer", r, |ui| {
                        ui.label("Drawer");
                        ui.area_motion(Motion::slide(vec2(-200.0, 0.0)));
                    });
                }
            },
            false,
        );
        h.step();
        assert!(!h.output().needs_repaint);
        *h.state_mut() = true;
        h.step();
        assert!(h.output().needs_repaint, "sliding in");
        h.steps(frames(ENTER));
        assert!(!h.output().needs_repaint, "in");
        *h.state_mut() = false;
        h.step();
        assert!(h.output().needs_repaint, "sliding out");
        assert!(h.query(Role::Label, "Drawer").is_none());
        h.steps(frames(EXIT));
        assert!(!h.output().needs_repaint, "out");
    }

    /// What `transformed` draws is drawn moved by its look, the rest as it is.
    #[test]
    fn transformed_moves_only_what_it_draws() {
        let mut h = Harness::new(|ui| {
            ui.transformed(Motion::slide(vec2(-100.0, 0.0)), 0.5, |ui| ui.paint_rect(Rect::from_min_size(vec2(100.0, 0.0), vec2(10.0, 10.0)), crate::geom::Color::WHITE, 0.0));
            ui.paint_rect(Rect::from_min_size(vec2(100.0, 20.0), vec2(10.0, 10.0)), crate::geom::Color::WHITE, 0.0);
        });
        h.step();
        let xs: Vec<f32> = h.output().quads.iter().filter(|q| q.color[0] == 1.0).map(|q| q.rect[0]).collect();
        assert_eq!(xs, vec![50.0, 100.0]);
    }
}
