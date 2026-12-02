//! Input for one frame. Fill a `UiInput` from your window events (the `winit` feature has an
//! adapter) and pass it to `Context::begin_frame`.

use crate::geom::Vec2;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    Backspace,
    Delete,
    Enter,
    Escape,
    Tab,
    A,
    C,
    V,
    X,
    Z,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub shift: bool,
    /// Control (Command on macOS).
    pub command: bool,
    pub alt: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum InputEvent {
    /// A key press (repeats included).
    Key(Key),
    /// Typed text (already composed by the platform).
    Text(String),
    /// Text pasted from the clipboard.
    Paste(String),
}

/// Mouse button state for one button.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct ButtonState {
    pub down: bool,
    /// Went down this frame.
    pub pressed: bool,
    /// Went up this frame.
    pub released: bool,
}

#[derive(Clone, Debug, Default)]
pub struct UiInput {
    /// Pointer position in UI points, or None when outside the window.
    pub pointer: Option<Vec2>,
    pub primary: ButtonState,
    pub secondary: ButtonState,
    /// Wheel movement this frame in points (positive y scrolls content up, as on a trackpad
    /// pushing content).
    pub wheel: Vec2,
    pub modifiers: Modifiers,
    pub events: Vec<InputEvent>,
    /// Seconds since some fixed start (for caret blink, tooltips and double clicks).
    pub time: f64,
}

impl UiInput {
    /// Clears the per-frame parts (pressed / released flags, wheel, events) after a frame,
    /// keeping what's held (button down, pointer, modifiers).
    pub fn end_frame(&mut self) {
        for b in [&mut self.primary, &mut self.secondary] {
            b.pressed = false;
            b.released = false;
        }
        self.wheel = Vec2::ZERO;
        self.events.clear();
    }
}
