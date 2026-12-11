//! A page changing as Web UI's pages do: what was shown fades out and shrinks a little at once, while the next page
//! loads, then the next fades in and grows back. So a change to a page much like the last is still seen.

use crate::geom::Vec2;
use crate::paint::Quad;
use crate::geom::Rect;
use crate::ui::Ui;

/// How long the page shown fades out (Web UI's `opacity 0.25s`).
const OUT: f64 = 0.25;
/// When the next page starts to show: Web UI shows it once it has loaded and at least this long after the change.
const HOLD: f64 = 0.3;
/// How long the next page fades and grows in (Web UI's `transform 0.3s`).
const IN: f64 = 0.3;
/// How far a page shrinks as it goes (Web UI's `scale(0.97)`).
const SHRINK: f32 = 0.03;

#[cfg(test)]
thread_local! {
    /// Times what the page shown drew was kept in a new allocation.
    static KEPT_ANEW: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// What the page shown drew since `mark`, kept in `last` (its allocation kept from frame to frame).
fn keep_drawn(painter: &crate::paint::Painter, mark: usize, last: &mut Vec<(Rect, Quad)>) {
    #[cfg(test)]
    let before = last.as_ptr();
    painter.drawn_since_into(mark, last);
    #[cfg(test)]
    if last.as_ptr() != before {
        KEPT_ANEW.with(|n| n.set(n.get() + 1));
    }
}

#[derive(Default)]
struct Transition {
    /// The page shown, and when it last changed.
    key: Option<u64>,
    since: f64,
    /// What the page before drew, fading out; and what the page shown drew last frame.
    old: Vec<(Rect, Quad)>,
    last: Vec<(Rect, Quad)>,
}

/// CSS's `ease`, near enough: slow in, slow out.
fn ease(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Fast at first, settling at the end (Web UI's `cubic-bezier(0.2, 0.8, 0.2, 1)`, near enough).
fn settle(t: f64) -> f64 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

/// How the page is drawn `t` seconds after a change: which page (the old one before `HOLD`), and its opacity and
/// scale. None once the change is done.
fn phase(t: f64) -> Option<(bool, f32, f32)> {
    if t < HOLD {
        let gone = settle(t / HOLD) as f32;
        Some((true, 1.0 - ease(t / OUT) as f32, 1.0 - SHRINK * gone))
    } else if t < HOLD + IN {
        let p = (t - HOLD) / IN;
        Some((false, ease(p) as f32, 1.0 - SHRINK * (1.0 - settle(p) as f32)))
    } else {
        None
    }
}

impl Ui<'_> {
    /// Draws page `key` with `f`, and when `key` changes from what it was last frame, changes it as Web UI's pages
    /// change: what the last page drew fades out and shrinks a little about the middle of this region at once,
    /// while `f` draws the next one hidden (its state loads and its widgets are laid out as usual), then the next
    /// fades and grows in. The window's popups aren't faded. Nothing moves with reduced motion turned on.
    pub fn page_transition<R>(&mut self, id_source: impl std::hash::Hash, key: u64, f: impl FnOnce(&mut Ui) -> R) -> R {
        if self.theme().reduce_motion {
            return f(self);
        }
        let id = self.make_id(id_source);
        let now = self.ctx.input().time;
        let mut st: Transition = self.ctx.take_state(id);
        match st.key {
            Some(k) if k != key => {
                // (Changing again while the old page is still going keeps it going)
                if now - st.since >= HOLD {
                    // (Swapped, so the page shown next keeps the old one's allocation)
                    std::mem::swap(&mut st.old, &mut st.last);
                    st.since = now;
                }
                st.key = Some(key);
            }
            Some(_) => {}
            None => {
                st.key = Some(key);
                st.since = f64::NEG_INFINITY;
            }
        }
        let centre: Vec2 = self.max_rect().center();
        let mark = self.ctx.painter.background_len();
        let out = match phase(now - st.since) {
            Some((true, opacity, scale)) => {
                self.ctx.painter.redraw(&st.old);
                self.ctx.painter.fade_since(mark, centre, opacity, scale);
                let hidden = self.ctx.painter.background_len();
                let out = f(self);
                self.ctx.painter.truncate_background(hidden);
                self.ctx.output.needs_repaint = true;
                out
            }
            Some((false, opacity, scale)) => {
                st.old.clear();
                let out = f(self);
                keep_drawn(&self.ctx.painter, mark, &mut st.last);
                self.ctx.painter.fade_since(mark, centre, opacity, scale);
                self.ctx.output.needs_repaint = true;
                out
            }
            None => {
                let out = f(self);
                keep_drawn(&self.ctx.painter, mark, &mut st.last);
                out
            }
        };
        *self.ctx.state::<Transition>(id) = st;
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Harness, Role};
    use crate::geom::Color;

    #[test]
    fn a_page_fades_out_then_the_next_fades_in() {
        assert_eq!(phase(0.0), Some((true, 1.0, 1.0)), "the old page as it was");
        let (old, o, s) = phase(0.2).unwrap();
        assert!(old && o < 0.2 && s < 1.0, "the old page nearly gone, smaller");
        let (old, o, s) = phase(HOLD + 0.01).unwrap();
        assert!(!old && o < 0.1 && s < 1.0, "the next page starting faint and small");
        let (_, o, _) = phase(HOLD + IN * 0.5).unwrap();
        assert!(o > 0.4 && o < 0.6);
        assert_eq!(phase(HOLD + IN), None, "then drawn as it is");
    }

    /// The page drawn changes at once (its widgets work), but what shows is the last page going, then the next.
    #[test]
    fn a_changed_page_shows_the_old_one_going_then_the_new_one() {
        let mut h = Harness::new_state(
            |ui, page: &mut u64| {
                let p = *page;
                ui.page_transition("t", p, |ui| {
                    let r = ui.button(if p == 1 { "First" } else { "Second" });
                    ui.paint_rect(Rect::from_min_size(r.rect.min, crate::geom::vec2(4.0, 4.0)), Color::rgb(p as f32 / 2.0, 0.0, 0.0), 0.0);
                });
            },
            1u64,
        );
        h.step();
        let first: Vec<_> = h.output().quads.clone();
        *h.state_mut() = 2;
        h.step();
        assert!(h.query(Role::Button, "Second").is_some(), "the next page is there to use");
        let red = |quads: &[Quad], v: f32| quads.iter().any(|q| (q.color[0] - v).abs() < 1e-4 && q.color[1] == 0.0 && q.color[3] > 0.0);
        assert!(red(&h.output().quads, 0.5), "the first page is drawn, going");
        assert!(!red(&h.output().quads, 1.0), "the next isn't shown yet");
        assert!(red(&first, 0.5));
        let frames = ((HOLD + IN) / (1.0 / 60.0)) as usize + 5;
        for _ in 0..frames {
            h.step();
        }
        assert!(red(&h.output().quads, 1.0) && !red(&h.output().quads, 0.5), "the next page, as it is");
        assert!(!h.output().needs_repaint, "and nothing more to draw");
    }

    /// A page drawn frame after frame keeps what it drew in the one allocation, not a new one each frame (it copied
    /// all of the page's quads into a new one every frame).
    #[test]
    fn a_page_drawn_again_keeps_what_it_drew_in_one_allocation() {
        let mut h = Harness::new(|ui| {
            ui.page_transition("t", 1, |ui| {
                for i in 0..20 {
                    ui.label(&format!("Line {i}"));
                }
            });
        });
        h.steps(2);
        let before = KEPT_ANEW.with(|n| n.get());
        h.steps(10);
        assert_eq!(KEPT_ANEW.with(|n| n.get()) - before, 0);
    }
}
