//! Builds `UiInput` from winit window events.

use crate::geom::vec2;
use crate::input::{InputEvent, Key, UiInput};
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::keyboard::{Key as WKey, NamedKey};

/// Collects window events between frames.
#[derive(Default)]
pub struct WinitInput {
    input: UiInput,
    /// Pixels per point (the window's scale factor).
    pub pixels_per_point: f32,
    /// Subtracted from pointer positions (in points), for a UI drawn at an offset in the window.
    pub origin: crate::geom::Vec2,
    /// Any event came since the last `take` (see `touched`).
    touched: bool,
}

impl WinitInput {
    pub fn new(pixels_per_point: f32) -> WinitInput {
        WinitInput { input: UiInput::default(), pixels_per_point, origin: crate::geom::Vec2::ZERO, touched: false }
    }

    /// Feeds one window event. Returns true when the UI may need a redraw.
    pub fn on_event(&mut self, event: &WindowEvent) -> bool {
        self.touched = true;
        let i = &mut self.input;
        match event {
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.pixels_per_point = *scale_factor as f32;
            }
            WindowEvent::CursorMoved { position, .. } => {
                let k = 1.0 / self.pixels_per_point.max(0.1);
                i.pointer = Some(vec2(position.x as f32 * k, position.y as f32 * k) - self.origin);
            }
            WindowEvent::CursorLeft { .. } => i.pointer = None,
            WindowEvent::MouseInput { state, button, .. } => {
                let b = match button {
                    MouseButton::Left => &mut i.primary,
                    MouseButton::Right => &mut i.secondary,
                    _ => return false,
                };
                let down = *state == ElementState::Pressed;
                if down && !b.down {
                    b.pressed = true;
                }
                if !down && b.down {
                    b.released = true;
                }
                b.down = down;
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let d = match delta {
                    MouseScrollDelta::LineDelta(x, y) => vec2(*x, *y) * 40.0,
                    MouseScrollDelta::PixelDelta(p) => vec2(p.x as f32, p.y as f32) * (1.0 / self.pixels_per_point.max(0.1)),
                };
                i.wheel += d;
            }
            WindowEvent::ModifiersChanged(m) => {
                let s = m.state();
                i.modifiers.shift = s.shift_key();
                i.modifiers.alt = s.alt_key();
                i.modifiers.command = if cfg!(target_os = "macos") { s.super_key() } else { s.control_key() };
                // AltGr is reported as Ctrl+Alt on Windows and Linux: it types a character, not a shortcut
                if !cfg!(target_os = "macos") && s.alt_key() && s.control_key() {
                    i.modifiers.command = false;
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state != ElementState::Pressed {
                    return false;
                }
                let key = match &event.logical_key {
                    WKey::Named(n) => match n {
                        NamedKey::ArrowLeft => Some(Key::Left),
                        NamedKey::ArrowRight => Some(Key::Right),
                        NamedKey::ArrowUp => Some(Key::Up),
                        NamedKey::ArrowDown => Some(Key::Down),
                        NamedKey::Home => Some(Key::Home),
                        NamedKey::End => Some(Key::End),
                        NamedKey::Backspace => Some(Key::Backspace),
                        NamedKey::Delete => Some(Key::Delete),
                        NamedKey::Enter => Some(Key::Enter),
                        NamedKey::Escape => Some(Key::Escape),
                        NamedKey::Tab => Some(Key::Tab),
                        _ => None,
                    },
                    WKey::Character(c) if i.modifiers.command => match c.to_lowercase().as_str() {
                        "a" => Some(Key::A),
                        "c" => Some(Key::C),
                        "v" => Some(Key::V),
                        "x" => Some(Key::X),
                        "z" => Some(Key::Z),
                        _ => None,
                    },
                    _ => None,
                };
                if let Some(k) = key {
                    i.events.push(InputEvent::Key(k));
                }
                if !i.modifiers.command
                    && let Some(t) = &event.text {
                        let t: String = t.chars().filter(|c| !c.is_control()).collect();
                        if !t.is_empty() {
                            i.events.push(InputEvent::Text(t));
                        }
                    }
            }
            _ => return false,
        }
        true
    }

    /// Adds clipboard text to paste (when the app sees Ctrl+V and reads its clipboard).
    pub fn paste(&mut self, text: String) {
        self.input.events.push(InputEvent::Paste(text));
        self.touched = true;
    }

    /// This frame's input, stamped with `time` seconds. Per-frame parts are cleared after.
    /// Whether the UI is being used: any event since the last `take`, or a button held (a
    /// drag). A UI not being used may be drawn less often.
    pub fn touched(&self) -> bool {
        self.touched || self.input.primary.down || self.input.secondary.down
    }

    pub fn take(&mut self, time: f64) -> UiInput {
        self.touched = false;
        self.input.time = time;
        let out = self.input.clone();
        self.input.end_frame();
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use winit::dpi::PhysicalPosition;
    use winit::event::DeviceId;
    use winit::keyboard::ModifiersState;

    fn device() -> DeviceId {
        // SAFETY: only compared, never handed to the platform.
        #[allow(unused_unsafe)]
        unsafe {
            DeviceId::dummy()
        }
    }

    #[test]
    fn the_pointer_is_in_points_from_the_uis_origin() {
        let mut w = WinitInput::new(2.0);
        w.origin = crate::geom::vec2(10.0, 0.0);
        assert!(w.on_event(&WindowEvent::CursorMoved { device_id: device(), position: PhysicalPosition::new(100.0, 40.0) }));
        assert_eq!(w.take(1.0).pointer, Some(crate::geom::vec2(40.0, 20.0)));
        w.on_event(&WindowEvent::CursorLeft { device_id: device() });
        assert_eq!(w.take(1.1).pointer, None);
    }

    #[test]
    fn a_press_and_release_last_one_frame_each() {
        let mut w = WinitInput::new(1.0);
        w.on_event(&WindowEvent::MouseInput { device_id: device(), state: ElementState::Pressed, button: MouseButton::Left });
        let pressed = w.take(1.0).primary;
        assert!(pressed.pressed && pressed.down);
        let held = w.take(1.1).primary;
        assert!(held.down && !held.pressed, "still down, no longer just pressed");
        w.on_event(&WindowEvent::MouseInput { device_id: device(), state: ElementState::Released, button: MouseButton::Left });
        let released = w.take(1.2).primary;
        assert!(released.released && !released.down);
        assert!(!w.on_event(&WindowEvent::MouseInput { device_id: device(), state: ElementState::Pressed, button: MouseButton::Middle }));
    }

    #[test]
    fn the_wheel_and_modifiers() {
        let mut w = WinitInput::new(1.0);
        w.on_event(&WindowEvent::MouseWheel { device_id: device(), delta: MouseScrollDelta::LineDelta(0.0, 1.0), phase: winit::event::TouchPhase::Moved });
        assert_eq!(w.take(1.0).wheel, crate::geom::vec2(0.0, 40.0));
        w.on_event(&WindowEvent::ModifiersChanged((ModifiersState::SHIFT | ModifiersState::CONTROL).into()));
        let m = w.take(1.1).modifiers;
        assert!(m.shift);
        assert_eq!(m.command, !cfg!(target_os = "macos"), "Ctrl is the command key except on macOS");
        // AltGr (Ctrl+Alt) types a character, not a shortcut
        w.on_event(&WindowEvent::ModifiersChanged((ModifiersState::ALT | ModifiersState::CONTROL).into()));
        assert!(!w.take(1.2).modifiers.command || cfg!(target_os = "macos"));
    }

    #[test]
    fn being_used_is_any_event_since_the_last_frame_or_a_button_held() {
        let mut w = WinitInput::new(1.0);
        assert!(!w.touched());
        w.on_event(&WindowEvent::MouseInput { device_id: device(), state: ElementState::Pressed, button: MouseButton::Left });
        assert!(w.touched());
        w.take(1.0);
        assert!(w.touched(), "the button is still held");
        w.paste("x".into());
        assert_eq!(w.take(1.1).events, vec![InputEvent::Paste("x".into())]);
    }
}
