//! Drives frames for the tests: a pointer that moves, presses and releases, and time that
//! passes, as a window would give them.

use crate::context::{Context, FrameOutput};
use crate::geom::{Rect, Vec2, vec2};
use crate::input::{ButtonState, UiInput};
use crate::ui::Ui;

pub(crate) struct Driver {
    pub ctx: Context,
    pub time: f64,
    pointer: Option<Vec2>,
}

impl Driver {
    pub fn new() -> Driver {
        Driver { ctx: Context::new(), time: 0.0, pointer: None }
    }

    /// One frame of `input` (the pointer kept from before when it gives none), 300 by 300 points.
    pub fn frame<R>(&mut self, mut input: UiInput, f: impl FnOnce(&mut Ui) -> R) -> (R, FrameOutput) {
        self.time += 0.05;
        input.time = self.time;
        input.pointer = input.pointer.or(self.pointer);
        self.pointer = input.pointer;
        let mut out = None;
        let output = self.ctx.run(input, Rect::from_min_size(Vec2::ZERO, vec2(300.0, 300.0)), |ui| out = Some(f(ui)));
        (out.unwrap(), output)
    }

    /// A frame with nothing happening.
    pub fn idle<R>(&mut self, f: impl FnOnce(&mut Ui) -> R) -> R {
        self.frame(UiInput::default(), f).0
    }

    /// The pointer moved to `p`.
    pub fn hover<R>(&mut self, p: Vec2, f: impl FnOnce(&mut Ui) -> R) -> R {
        self.frame(UiInput { pointer: Some(p), ..Default::default() }, f).0
    }

    /// A click at `p`: a frame pressing, then one releasing, whose result is returned.
    pub fn click<R>(&mut self, p: Vec2, mut f: impl FnMut(&mut Ui) -> R) -> R {
        self.hover(p, &mut f);
        self.frame(UiInput { pointer: Some(p), primary: ButtonState { down: true, pressed: true, released: false }, ..Default::default() }, &mut f);
        self.frame(UiInput { pointer: Some(p), primary: ButtonState { down: false, pressed: false, released: true }, ..Default::default() }, &mut f).0
    }
}
