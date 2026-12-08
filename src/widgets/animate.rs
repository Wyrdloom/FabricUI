//! Small animations, timed by the frames' clock (`UiInput::time`): a value easing between two
//! states, and what a closure draws at an opacity of its own. So a widget grows into another, or
//! fades in, as Web UI's transitions do.

use crate::ui::Ui;

/// Web UI's transitions' length (its `0.25s`–`0.3s`), in seconds: a sensible `animate_bool` time.
pub const TRANSITION: f64 = 0.28;

/// How long something floating takes to come (a menu, a dialog, a drawer), in seconds: quick, as
/// a desktop's windows open. Eased out: fast at first, settling as it arrives.
pub const ENTER: f64 = 0.2;

/// How long something floating takes to go, in seconds: a little quicker than it came, eased in
/// (slow to leave, then gone).
pub const EXIT: f64 = 0.15;

/// Where an `animate_bool` is: how far toward on (0 to 1, at a steady pace), and when it was
/// last drawn.
#[derive(Default)]
struct Animation {
    started: bool,
    at: f64,
    time: f64,
}

/// Fast at first, settling at the end (CSS's `ease-out`, near enough).
pub fn ease_out(t: f32) -> f32 {
    let t = if t.is_nan() { 1.0 } else { t.clamp(0.0, 1.0) };
    1.0 - (1.0 - t).powi(3)
}

impl Ui<'_> {
    /// How far the change of `on` has gone, 0 (off) to 1 (on), eased out, over `seconds` of the
    /// frames' clock: it starts where it was when `on` changes again partway. The first time
    /// it's asked it's where `on` is, with nothing to animate. While it's between, the next frame
    /// is asked for; with reduced motion (`Theme::reduce_motion`) it's where `on` is at once.
    pub fn animate_bool(&mut self, id_source: impl std::hash::Hash, on: bool, seconds: f64) -> f32 {
        self.animate_bool_timed(id_source, on, seconds, seconds)
    }

    /// `animate_bool`, taking `enter` seconds to go on and `exit` to go off (`ENTER` and `EXIT`
    /// for something floating coming and going). Eased out going on and in going off: what comes
    /// arrives softly, and what goes leaves slowly then quickly.
    pub fn animate_bool_timed(&mut self, id_source: impl std::hash::Hash, on: bool, enter: f64, exit: f64) -> f32 {
        let id = self.make_id(id_source);
        let now = self.ctx.input().time;
        let target = if on { 1.0 } else { 0.0 };
        let seconds = if on { enter } else { exit };
        let still = self.theme().reduce_motion || !seconds.is_finite() || seconds <= 0.0;
        let st = self.ctx.state::<Animation>(id);
        if !st.started || still {
            *st = Animation { started: true, at: target, time: now };
        }
        // (At rest and now going the other way: it moves on by a frame at most, not by the time since it was last
        // drawn, which after a while without frames had it arrive at once)
        if (st.at == 0.0 || st.at == 1.0) && st.at != target {
            st.time = now - (now - st.time).clamp(0.0, 1.0 / 60.0);
        }
        // (A clock gone back moves it on by nothing)
        let step = ((now - st.time).max(0.0) / seconds.max(f64::MIN_POSITIVE)).min(1.0);
        st.at = if on { (st.at + step).min(1.0) } else { (st.at - step).max(0.0) };
        st.time = now;
        let at = st.at;
        if at != target {
            self.ctx.output.needs_repaint = true;
        }
        // (`ease_out` of how far on it is: going back off, that's slow to leave then quick)
        ease_out(at as f32)
    }

    /// Asks for the next frame at once (`FrameOutput::needs_repaint`): what this frame changed
    /// (a panel dragged elsewhere) is drawn where it is now without waiting for more input.
    pub fn request_repaint(&mut self) {
        self.ctx.output.needs_repaint = true;
    }

    /// Asks for a frame `seconds` from this one even when nothing happens
    /// (`FrameOutput::repaint_after`): something moving at a pace of its own, a few frames a
    /// second, or changing at a time known ahead (a clock's next minute). The soonest asked for
    /// this frame is kept; a time that isn't a number, or is below zero, asks for none.
    pub fn request_repaint_after(&mut self, seconds: f64) {
        self.ctx.request_repaint_after(seconds);
    }

    /// Runs `f`, drawing what it draws in this UI's layer (in the window, or in the popup it's
    /// in) at `opacity` (0 to 1) of its own, as a web page's `opacity`: content fading in or out.
    /// Its widgets work as at full opacity.
    pub fn with_opacity<R>(&mut self, opacity: f32, f: impl FnOnce(&mut Ui) -> R) -> R {
        let layer = self.layer;
        let mark = self.ctx.painter.target_len(layer);
        let out = f(self);
        if opacity < 1.0 || opacity.is_nan() {
            self.ctx.painter.fade_target_since(layer, mark, opacity);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Harness;
    use crate::geom::{Color, Rect, vec2};

    /// A frame asked for later comes back as `repaint_after`, the soonest of those asked for in
    /// the frame, and only for that frame; nonsense is ignored.
    #[test]
    fn a_frame_asked_for_later_keeps_the_soonest_asked() {
        let mut h = Harness::new_state(
            |ui, asks: &mut Vec<f64>| {
                for s in asks.iter() {
                    ui.request_repaint_after(*s);
                }
            },
            vec![0.5, 0.1, f64::NAN, -1.0, 2.0],
        );
        assert_eq!(h.step().repaint_after, Some(0.1));
        h.state_mut().clear();
        assert_eq!(h.step().repaint_after, None, "asked for one frame only");
    }

    #[test]
    fn ease_out_starts_fast_and_settles() {
        assert_eq!(ease_out(0.0), 0.0);
        assert_eq!(ease_out(1.0), 1.0);
        assert!(ease_out(0.5) > 0.8, "most of the way by half the time");
        assert_eq!(ease_out(f32::NAN), 1.0);
    }

    /// Changed, it eases from where it was to where it's going over its time, asking for frames
    /// until it's there; first drawn, it's where it is.
    #[test]
    fn an_animated_bool_eases_over_its_time_and_then_rests() {
        let mut h = Harness::new_state(
            |ui, s: &mut (bool, Vec<f32>)| {
                let t = ui.animate_bool("open", s.0, TRANSITION);
                s.1.push(t);
            },
            (true, Vec::new()),
        );
        h.step();
        assert_eq!(h.state().1.last(), Some(&1.0), "drawn open at first, nothing to animate");
        assert!(!h.output().needs_repaint);
        h.state_mut().0 = false;
        h.step();
        let t = *h.state().1.last().unwrap();
        assert!(t > 0.0 && t < 1.0, "closing: {t}");
        assert!(h.output().needs_repaint, "the next frame is asked for");
        // Opened again partway, it turns back from where it was
        h.state_mut().0 = true;
        h.step();
        let back = *h.state().1.last().unwrap();
        assert!(back > t, "{back} after {t}");
        h.state_mut().0 = false;
        let frames = (TRANSITION * 60.0) as usize + 4;
        h.steps(frames);
        assert_eq!(h.state().1.last(), Some(&0.0), "closed once its time has gone");
        h.step();
        assert!(!h.output().needs_repaint, "and at rest");
        let seen = &h.state().1;
        assert!(seen.windows(2).skip(3).all(|w| w[1] <= w[0]), "closing all the way: {seen:?}");
    }

    /// Changed after a while with no frames, it still eases from where it rested (it arrived at once).
    #[test]
    fn a_change_after_idle_time_still_animates() {
        let mut h = Harness::new_state(|ui, s: &mut (bool, f32)| s.1 = ui.animate_bool_timed("help", s.0, 0.2, 0.15), (false, 0.0));
        h.step();
        h.pass_time(3.0);
        h.state_mut().0 = true;
        h.step();
        let t = h.state().1;
        assert!(t < 0.5, "starts from closed: {t}");
    }

    #[test]
    fn with_reduced_motion_it_changes_at_once() {
        let mut h = Harness::new_state(|ui, s: &mut (bool, f32)| s.1 = ui.animate_bool("open", s.0, TRANSITION), (false, 0.0));
        h.ctx().theme.reduce_motion = true;
        h.step();
        h.state_mut().0 = true;
        h.step();
        assert_eq!(h.state().1, 1.0);
    }

    /// What's drawn in it is drawn at its opacity, in the window and in a popup; what's drawn
    /// after isn't.
    #[test]
    fn with_opacity_draws_its_content_at_that_opacity() {
        let red = Color::rgb(1.0, 0.0, 0.0);
        let blue = Color::rgb(0.0, 0.0, 1.0);
        let mut h = Harness::new(|ui| {
            ui.with_opacity(0.25, |ui| ui.paint_rect(Rect::from_min_size(vec2(0.0, 0.0), vec2(10.0, 10.0)), red, 0.0));
            ui.paint_rect(Rect::from_min_size(vec2(20.0, 0.0), vec2(10.0, 10.0)), blue, 0.0);
            ui.floating_area("over", Rect::from_min_size(vec2(100.0, 100.0), vec2(50.0, 50.0)), |ui| {
                ui.paint_rect(Rect::from_min_size(vec2(100.0, 100.0), vec2(10.0, 10.0)), blue, 0.0);
                ui.with_opacity(0.5, |ui| ui.paint_rect(Rect::from_min_size(vec2(120.0, 100.0), vec2(10.0, 10.0)), red, 0.0));
            });
        });
        h.step();
        let alphas = |c: Color| -> Vec<f32> { h.output().quads.iter().filter(|q| q.color[..3] == c.0[..3]).map(|q| q.color[3]).collect() };
        let mut reds = alphas(red);
        reds.sort_by(f32::total_cmp);
        assert_eq!(reds, vec![0.25, 0.5]);
        assert_eq!(alphas(blue), vec![1.0, 1.0]);
    }
}
