//! Builds `UiInput` from winit window events.

use crate::context::{CursorIcon, FrameOutput, Id};
use crate::geom::vec2;
use crate::input::{Ime, ImeChange, ImeFocus, ImeGuard, InputEvent, Key, UiInput};
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::keyboard::{Key as WKey, KeyCode, NamedKey, PhysicalKey};

/// The `Key` for a named key.
fn named_key(n: &NamedKey) -> Option<Key> {
    Some(match n {
        NamedKey::ArrowLeft => Key::Left,
        NamedKey::ArrowRight => Key::Right,
        NamedKey::ArrowUp => Key::Up,
        NamedKey::ArrowDown => Key::Down,
        NamedKey::Home => Key::Home,
        NamedKey::End => Key::End,
        NamedKey::PageUp => Key::PageUp,
        NamedKey::PageDown => Key::PageDown,
        NamedKey::Insert => Key::Insert,
        NamedKey::Backspace => Key::Backspace,
        NamedKey::Delete => Key::Delete,
        NamedKey::Enter => Key::Enter,
        NamedKey::Escape => Key::Escape,
        NamedKey::Tab => Key::Tab,
        NamedKey::Space => Key::Space,
        NamedKey::ContextMenu => Key::ContextMenu,
        NamedKey::F1 => Key::F1,
        NamedKey::F2 => Key::F2,
        NamedKey::F3 => Key::F3,
        NamedKey::F4 => Key::F4,
        NamedKey::F5 => Key::F5,
        NamedKey::F6 => Key::F6,
        NamedKey::F7 => Key::F7,
        NamedKey::F8 => Key::F8,
        NamedKey::F9 => Key::F9,
        NamedKey::F10 => Key::F10,
        NamedKey::F11 => Key::F11,
        NamedKey::F12 => Key::F12,
        NamedKey::F13 => Key::F13,
        NamedKey::F14 => Key::F14,
        NamedKey::F15 => Key::F15,
        NamedKey::F16 => Key::F16,
        NamedKey::F17 => Key::F17,
        NamedKey::F18 => Key::F18,
        NamedKey::F19 => Key::F19,
        NamedKey::F20 => Key::F20,
        NamedKey::F21 => Key::F21,
        NamedKey::F22 => Key::F22,
        NamedKey::F23 => Key::F23,
        NamedKey::F24 => Key::F24,
        _ => return None,
    })
}

/// The `Key` where the key is on a US keyboard, for a key whose character isn't one `Key` has
/// (a letter typed in another script with Ctrl held: Ctrl+S on a Russian layout is still S).
fn physical_key(code: KeyCode) -> Option<Key> {
    use KeyCode::*;
    let c = match code {
        KeyA => 'a', KeyB => 'b', KeyC => 'c', KeyD => 'd', KeyE => 'e', KeyF => 'f', KeyG => 'g', KeyH => 'h', KeyI => 'i',
        KeyJ => 'j', KeyK => 'k', KeyL => 'l', KeyM => 'm', KeyN => 'n', KeyO => 'o', KeyP => 'p', KeyQ => 'q', KeyR => 'r',
        KeyS => 's', KeyT => 't', KeyU => 'u', KeyV => 'v', KeyW => 'w', KeyX => 'x', KeyY => 'y', KeyZ => 'z',
        Digit0 | Numpad0 => '0', Digit1 | Numpad1 => '1', Digit2 | Numpad2 => '2', Digit3 | Numpad3 => '3', Digit4 | Numpad4 => '4',
        Digit5 | Numpad5 => '5', Digit6 | Numpad6 => '6', Digit7 | Numpad7 => '7', Digit8 | Numpad8 => '8', Digit9 | Numpad9 => '9',
        Minus | NumpadSubtract => '-', Equal => '=', NumpadAdd => '+', Comma | NumpadComma => ',', Period | NumpadDecimal => '.',
        Slash | NumpadDivide => '/', Backslash => '\\', Semicolon => ';', Quote => '\'', Backquote => '`', BracketLeft => '[',
        BracketRight => ']',
        _ => return None,
    };
    Key::from_char(c)
}

/// The `Key` a key event is: its meaning in the layout, or, for a shortcut (`command` held, or Alt),
/// where it is when that isn't a key `Key` has: Ctrl+S on a Russian layout is still S. A
/// character typed with AltGr or Option (€, @) is never taken for the letter key it's typed on.
fn key_of(logical: &WKey, physical: PhysicalKey, command: bool) -> Option<Key> {
    let by_meaning = match logical {
        WKey::Named(n) => named_key(n),
        WKey::Character(c) => {
            let mut chars = c.chars();
            match (chars.next(), chars.next()) {
                (Some(ch), None) => Key::from_char(ch),
                _ => None,
            }
        }
        _ => None,
    };
    by_meaning.or(match physical {
        PhysicalKey::Code(code) if command => physical_key(code),
        _ => None,
    })
}

/// Whether the modifiers held make keys shortcuts, which type nothing: the command key, or (but
/// on macOS, where Option types characters) Alt, without Ctrl on Windows, which reports AltGr as
/// Ctrl+Alt, and it types.
fn is_shortcut(m: crate::input::Modifiers) -> bool {
    m.command || (m.alt && !(m.ctrl && ALTGR_IS_CTRL_ALT) && !cfg!(target_os = "macos"))
}

/// Windows reports AltGr as Ctrl+Alt. Linux has AltGr as a modifier of its own (xkb's Mod5,
/// which winit doesn't report), so Ctrl+Alt there is Ctrl and Alt, a shortcut.
const ALTGR_IS_CTRL_ALT: bool = cfg!(target_os = "windows");

/// Whether the window gives up the mouse capture as it loses keyboard focus, and a button held
/// then is let go elsewhere (winit releases its capture on `WM_CAPTURECHANGED`).
const LOSES_CAPTURE_WITH_FOCUS: bool = cfg!(target_os = "windows");

/// Fabric UI's modifiers from winit's. The command key is Ctrl, or Command on macOS, and not
/// when Ctrl comes with Alt where that's AltGr (`altgr_is_ctrl_alt`), which types characters.
fn modifiers(s: winit::keyboard::ModifiersState, macos: bool, altgr_is_ctrl_alt: bool) -> crate::input::Modifiers {
    let command = if macos { s.super_key() } else { s.control_key() && !(altgr_is_ctrl_alt && s.alt_key()) };
    crate::input::Modifiers { shift: s.shift_key(), alt: s.alt_key(), ctrl: s.control_key(), command }
}

/// What the window is asked, in order, for a change of the input method (`ImeFocus::frame`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum ImeCall {
    /// `set_ime_allowed`.
    Allow(bool),
    /// Drop what the input method is composing (macOS: AppKit keeps composing through winit's
    /// off and on, so the next key would carry on in the field focus moved to).
    Discard,
}

/// The calls for `change`, with `discards` where the input method needs telling to drop what it
/// composes (macOS). Turning it off and on again drops it everywhere else winit runs.
fn ime_calls(change: ImeChange, discards: bool) -> Vec<ImeCall> {
    let discard = discards.then_some(ImeCall::Discard);
    match change {
        ImeChange::On => vec![ImeCall::Allow(true)],
        ImeChange::Off => discard.into_iter().chain([ImeCall::Allow(false)]).collect(),
        ImeChange::Moved => discard.into_iter().chain([ImeCall::Allow(false), ImeCall::Allow(true)]).collect(),
        ImeChange::Same => Vec::new(),
    }
}

/// Tells AppKit's input method for the window's view to drop what it's composing
/// (`NSTextInputContext.discardMarkedText`), which winit's `set_ime_allowed(false)` doesn't.
#[cfg(target_os = "macos")]
fn discard_marked_text(window: &winit::window::Window) {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let Ok(handle) = window.window_handle() else { return };
    let RawWindowHandle::AppKit(h) = handle.as_raw() else { return };
    let view = h.ns_view.as_ptr().cast::<AnyObject>();
    // SAFETY: the view is the window's live NSView, and winit calls this on the main thread;
    // `inputContext` (an NSResponder method) returns an object or nil, and `discardMarkedText`
    // takes nothing and returns nothing.
    unsafe {
        let context: *mut AnyObject = msg_send![view, inputContext];
        if !context.is_null() {
            let _: () = msg_send![context, discardMarkedText];
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn discard_marked_text(_window: &winit::window::Window) {}

/// What the event loop waits for after a frame: input, or the time `out` asks for another frame
/// at (`FrameOutput::repaint_after`: glyphs the atlas had no room for, tried again), from `now`.
/// Set it in `ApplicationHandler::about_to_wait`, and draw a frame when
/// `StartCause::ResumeTimeReached` comes.
pub fn control_flow(out: &FrameOutput, now: std::time::Instant) -> winit::event_loop::ControlFlow {
    use winit::event_loop::ControlFlow;
    match out.repaint_delay().and_then(|d| now.checked_add(d)) {
        Some(at) => ControlFlow::WaitUntil(at),
        None => ControlFlow::Wait,
    }
}

/// The winit cursor for a `CursorIcon`.
pub fn cursor_icon(c: CursorIcon) -> winit::window::CursorIcon {
    use winit::window::CursorIcon as W;
    match c {
        CursorIcon::Default => W::Default,
        CursorIcon::PointingHand => W::Pointer,
        CursorIcon::Text => W::Text,
        CursorIcon::ResizeHorizontal => W::EwResize,
        CursorIcon::ResizeVertical => W::NsResize,
        CursorIcon::ResizeNwSe => W::NwseResize,
        CursorIcon::ResizeNeSw => W::NeswResize,
        CursorIcon::Grab => W::Grab,
        CursorIcon::Grabbing => W::Grabbing,
    }
}

/// Collects window events between frames.
///
/// Events can come faster than frames, and reach the UI in the order they happened: a frame
/// ends wherever one could change where the next goes (each key press, a mouse button, the
/// modifiers changing, the wheel turned somewhere else; see `InputQueue`), and what follows waits for a frame of its own. `has_events`
/// says another frame is wanted (the app requests a redraw for it).
///
/// Unlike Fabric GTK's adapter, this one can't hold a key back for the input method of the
/// widget focused once the keys before it have run (`InputQueue::focus_may_change`): the
/// system's input method has already had each key when winit hands it here. So a key typed
/// before the frame of one that moves focus (Tab, Escape out of a menu, Enter in a dialog, a
/// click) went through the input method as the last frame left it, on or off. What it still
/// composes or types for a field focus has left is dropped (`ImeGuard`, see `apply_output`),
/// so nothing reaches the wrong field, but that key may be typed raw where it would have been
/// composed, or dropped with what was composing.
#[derive(Default)]
pub struct WinitInput {
    input: UiInput,
    queue: crate::input::InputQueue,
    alt_tap: crate::input::AltTap,
    /// Pixels per point (the window's scale factor).
    pub pixels_per_point: f32,
    /// Subtracted from pointer positions (in points), for a UI drawn at an offset in the window.
    pub origin: crate::geom::Vec2,
    /// Any event came since the last `take` (see `touched`).
    touched: bool,
    /// Which text field the input method is on for (see `apply_output`).
    ime: ImeFocus,
    /// What the input method still sends for a field focus has left, kept from the one it has
    /// now (see `ImeGuard`).
    ime_guard: ImeGuard,
    /// Where the Alt key held is: its release may not be Alt by meaning (with Shift held, xkb's
    /// Alt is Meta, which winit leaves unnamed).
    alt_key: Option<PhysicalKey>,
    /// The buttons down, as their events said (primary, secondary): released when the window
    /// loses focus.
    held: [bool; 2],
    /// When the last frame was taken, and its time: a button change is timed from it, on the
    /// frames' clock (see `button_time`).
    clock: Option<(std::time::Instant, f64)>,
}

impl WinitInput {
    pub fn new(pixels_per_point: f32) -> WinitInput {
        WinitInput { pixels_per_point, ..Default::default() }
    }

    /// A key went down (`key`, when it's one `Key` has), typing `text` (when it types any, and
    /// no shortcut is held), with the modifiers held now: the key's own text shares its frame.
    #[cfg(test)]
    fn key_down(&mut self, key: Option<Key>, text: Option<&str>) {
        self.key_input(key, text, false);
    }

    /// A key went down, as `key_down`, or repeated (`repeat`): a repeat is dropped, its text
    /// too, while a repeat of it waits (see `InputQueue::key_repeat`).
    fn key_input(&mut self, key: Option<Key>, text: Option<&str>, repeat: bool) {
        if let Some(k) = key {
            if repeat {
                self.queue.key_repeat(k, self.input.modifiers);
            } else {
                self.queue.key(k, self.input.modifiers);
            }
        }
        if !is_shortcut(self.input.modifiers)
            && let Some(t) = text
        {
            let t: String = t.chars().filter(|c| !c.is_control()).collect();
            if t.is_empty() {
                return;
            }
            if key.is_some() {
                self.queue.key_text(t, self.input.modifiers);
            } else {
                self.queue.text(t, self.input.modifiers);
            }
        }
    }

    /// A key event (`WindowEvent::KeyboardInput`'s parts, as winit's `KeyEvent` can't be made
    /// outside winit).
    fn keyboard(&mut self, logical: &WKey, physical: PhysicalKey, state: ElementState, repeat: bool, synthetic: bool, text: Option<&str>) -> bool {
        // On gaining focus winit makes up presses for the keys held then (and releases on losing
        // it): the key that brought the window up (Enter in a launcher, Super+1) isn't the UI's.
        // The modifiers held come by `ModifiersChanged`
        if synthetic {
            return false;
        }
        let alt = matches!(logical, WKey::Named(NamedKey::Alt));
        if state != ElementState::Pressed {
            let alt = alt || self.alt_key == Some(physical);
            if alt {
                self.alt_key = None;
                if self.alt_tap.alt_released() {
                    self.queue.push(InputEvent::AltTapped);
                }
            }
            return alt;
        }
        if alt {
            self.alt_key = Some(physical);
            let m = self.input.modifiers;
            self.alt_tap.alt_pressed(m.shift || m.ctrl || m.command);
        } else {
            // A repeat too: a key held from before Alt, repeating while Alt is held, is Alt+key
            self.alt_tap.other_pressed();
        }
        let shortcut = is_shortcut(self.input.modifiers);
        self.key_input(key_of(logical, physical, shortcut), text, repeat);
        true
    }

    /// Shows what a frame asks of the window: its cursor, and the input method turned on at the
    /// focused text field's caret (drawn at `origin` in the window). `focused` is the widget
    /// focused after the frame (`Context::focused`).
    ///
    /// When focus goes straight from one text field to another, the input method is turned off
    /// and on again: winit has no reset of its own, and that drops what it was composing on
    /// Windows, X11 and Wayland; on macOS AppKit is told to drop it too (see `ime_calls`), so
    /// text composed in one field isn't typed into the other. One that types what it composed
    /// as it's turned off (IBus Hangul; on Wayland after it's on again) is kept out too
    /// (`ImeGuard`).
    pub fn apply_output(&mut self, window: &winit::window::Window, out: &FrameOutput, focused: Option<Id>) {
        window.set_cursor(cursor_icon(out.cursor));
        for call in self.ime_frame(out.ime.is_some(), focused) {
            match call {
                ImeCall::Allow(on) => window.set_ime_allowed(on),
                ImeCall::Discard => discard_marked_text(window),
            }
        }
        if let Some(ime) = out.ime {
            let r = ime.rect.translate(self.origin);
            window.set_ime_cursor_area(winit::dpi::LogicalPosition::new(r.min.x, r.min.y), winit::dpi::LogicalSize::new(r.width().max(1.0), r.height()));
        }
    }

    /// What the window is asked for the input method after a frame (`on` when it asked for it):
    /// as focus leaves the text field it's for, what it sends next may still be that field's.
    fn ime_frame(&mut self, on: bool, focused: Option<Id>) -> Vec<ImeCall> {
        let change = self.ime.frame(on, focused);
        // A preedit waiting behind what moved focus would be shown in the field focused now: an
        // empty one after it clears it (see `ImeGuard::target_changed`)
        if matches!(change, ImeChange::Off | ImeChange::Moved) && self.ime_guard.target_changed() {
            self.queue.push(InputEvent::Ime(Ime::Preedit { text: String::new(), cursor: None }));
        }
        ime_calls(change, cfg!(target_os = "macos"))
    }

    /// Feeds one window event. Returns true when the UI may need a redraw.
    pub fn on_event(&mut self, event: &WindowEvent) -> bool {
        self.on_event_at(event, std::time::Instant::now())
    }

    /// When a button change that came at `now` happened, on the frames' clock: the last frame's
    /// time and the time since it was taken (frames are taken with seconds since a fixed start,
    /// as `UiInput::time` says). None before the first frame: it's timed by the frame taking it.
    fn button_time(&self, now: std::time::Instant) -> Option<f64> {
        self.clock.map(|(taken, time)| time + now.saturating_duration_since(taken).as_secs_f64())
    }

    /// `on_event` for an event that came at `now`.
    fn on_event_at(&mut self, event: &WindowEvent, now: std::time::Instant) -> bool {
        self.touched = true;
        let time = self.button_time(now);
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
            // A file from another app let go over the window, where the pointer was last seen
            // (winit doesn't say where): each in a frame of its own
            WindowEvent::DroppedFile(path) => self.queue.push(InputEvent::Dropped { files: vec![path.clone()], at: i.pointer }),
            WindowEvent::MouseInput { state, button, .. } => {
                if *state == ElementState::Pressed {
                    self.alt_tap.other_pressed();
                }
                let primary = match button {
                    MouseButton::Left => true,
                    MouseButton::Right => false,
                    // (Only counted, for double clicks)
                    _ if *state == ElementState::Pressed => {
                        self.queue.other_press();
                        return true;
                    }
                    _ => return false,
                };
                let down = *state == ElementState::Pressed;
                self.held[usize::from(!primary)] = down;
                // With the modifiers held now, and where the pointer is now, not when the frame
                // runs, and timed by when it came, for double clicks
                match time {
                    Some(t) => self.queue.button_timed(primary, down, i.modifiers, i.pointer, t),
                    None => self.queue.button(primary, down, i.modifiers, i.pointer),
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                // Alt held while scrolling isn't tapped
                self.alt_tap.other_pressed();
                let d = match delta {
                    MouseScrollDelta::LineDelta(x, y) => vec2(*x, *y) * 40.0,
                    MouseScrollDelta::PixelDelta(p) => vec2(p.x as f32, p.y as f32) * (1.0 / self.pixels_per_point.max(0.1)),
                };
                // Where the pointer is now, not when the frame runs
                self.queue.wheel(d, i.modifiers, i.pointer);
            }
            WindowEvent::ModifiersChanged(m) => {
                i.modifiers = modifiers(m.state(), cfg!(target_os = "macos"), ALTGR_IS_CTRL_ALT);
            }
            WindowEvent::Focused(focused) => {
                // An Alt held as focus comes or goes isn't tapped (Alt+Tab between windows)
                self.alt_tap.focus_changed();
                if !focused {
                    self.focus_lost(LOSES_CAPTURE_WITH_FOCUS);
                }
            }
            WindowEvent::KeyboardInput { event, is_synthetic, .. } => {
                return self.keyboard(&event.logical_key, event.physical_key, event.state, event.repeat, *is_synthetic, event.text.as_deref());
            }
            WindowEvent::Ime(ime) => {
                use winit::event::Ime as W;
                // What it sends for a field focus has left is dropped
                let e = match ime {
                    W::Enabled => Ime::Enabled,
                    W::Disabled => Ime::Disabled,
                    W::Commit(t) if !self.ime_guard.commit(t) => return false,
                    W::Commit(t) => Ime::Commit(t.clone()),
                    W::Preedit(t, _) if !self.ime_guard.preedit(t) => return false,
                    W::Preedit(t, cursor) => {
                        // winit's caret is in bytes: ours is in characters
                        let chars = |b: usize| t.get(..b.min(t.len())).map_or(0, |s| s.chars().count());
                        Ime::Preedit { text: t.clone(), cursor: cursor.map(|(a, b)| (chars(a), chars(b))) }
                    }
                };
                self.queue.push(InputEvent::Ime(e));
            }
            _ => return false,
        }
        true
    }

    /// The window lost keyboard focus. Where that loses the mouse capture too (`loses_capture`:
    /// Windows), a button held is let go in the window taking focus, and no release comes here:
    /// it's let go now, or the pointer drags with nothing held and the next press is lost. At no
    /// place, so it ends a drag but clicks nothing: the user never let go here. Elsewhere (X11,
    /// Wayland, macOS) the pointer stays grabbed, and the real release still comes.
    fn focus_lost(&mut self, loses_capture: bool) {
        if !loses_capture {
            return;
        }
        for (n, held) in std::mem::take(&mut self.held).into_iter().enumerate() {
            if held {
                self.queue.button(n == 0, false, self.input.modifiers, None);
            }
        }
    }

    /// Adds a screen reader's request (from AccessKit's adapter, with the `accesskit` feature).
    pub fn access_request(&mut self, r: crate::access::AccessRequest) {
        self.queue.access(r);
        self.touched = true;
    }

    /// Whether to paste the clipboard after the frame last taken, whose output is `out`: it had
    /// the paste shortcut (Ctrl+V, Ctrl+Shift+V; Command on macOS), and the widget focused
    /// didn't take it as a key (a terminal's plain Ctrl+V, `FrameOutput::paste_is_key`). Read
    /// the clipboard then and give its text to `paste`.
    pub fn wants_paste(&self, out: &FrameOutput) -> bool {
        self.queue.wants_paste().is_some() && !out.paste_is_key
    }

    /// Adds clipboard text to paste. Given right after a frame that had the paste shortcut
    /// (Ctrl+V; see `wants_paste`), it's pasted next, before anything pressed after the
    /// shortcut; otherwise (a menu's Paste) after everything waiting.
    pub fn paste(&mut self, text: String) {
        self.queue.paste(text);
        self.touched = true;
    }

    /// Whether the UI is being used: any event since the last `take`, or a button held (a
    /// drag). A UI not being used may be drawn less often.
    pub fn touched(&self) -> bool {
        self.touched || self.input.primary.down || self.input.secondary.down || self.queue.has_events()
    }

    /// This frame's input, stamped with `time` seconds: the first batch of events waiting (see
    /// `WinitInput`). What happened is cleared after; what's held (buttons, the pointer,
    /// modifiers) stays. `time` is seconds since a fixed start (`UiInput::time`): button changes
    /// are timed by it, by when they came after the frame before, for double clicks.
    pub fn take(&mut self, time: f64) -> UiInput {
        self.take_at(time, std::time::Instant::now())
    }

    /// `take` at `now`.
    fn take_at(&mut self, time: f64, now: std::time::Instant) -> UiInput {
        self.clock = time.is_finite().then_some((now, time));
        self.input.time = time;
        let out = self.queue.take(&mut self.input);
        self.touched = self.queue.has_events();
        out
    }

    /// Events are waiting for a frame of their own: draw another frame.
    pub fn has_events(&self) -> bool {
        self.queue.has_events()
    }
}

/// A window's accessibility, through AccessKit's winit adapter (the `accesskit-winit` feature):
/// the frame's tree goes to the platform's screen readers, and their requests come back into
/// the input as `InputEvent::Access`.
///
/// Create it before the window is first shown (build the window with `with_visible(false)`,
/// make this, then `set_visible(true)`), pass it every window event, and give it each frame's
/// output. Screen reader requests arrive on another thread: `wake` is called then, to have the
/// app draw a frame (`window.request_redraw()`).
#[cfg(feature = "accesskit-winit")]
pub struct AccessKitWinit {
    adapter: accesskit_winit::Adapter,
    shared: std::sync::Arc<AccessShared>,
}

#[cfg(feature = "accesskit-winit")]
#[derive(Default)]
struct AccessShared {
    requests: std::sync::Mutex<Vec<crate::access::AccessRequest>>,
    /// The text runs of the tree last sent, to read text selections back in.
    runs: std::sync::Mutex<crate::access::TextRuns>,
    active: std::sync::atomic::AtomicBool,
    wake: std::sync::OnceLock<Box<dyn Fn() + Send + Sync>>,
}

#[cfg(feature = "accesskit-winit")]
impl AccessShared {
    fn wake(&self) {
        if let Some(w) = self.wake.get() {
            w();
        }
    }
}

/// Adds a screen reader's request to those waiting for a frame. They keep coming while no frame
/// runs (the window minimised, or hidden on macOS, where it isn't asked to redraw), so at most
/// `MAX_ACCESS_REQUESTS` wait: the oldest go.
#[cfg_attr(not(feature = "accesskit-winit"), allow(dead_code))]
fn push_request(waiting: &mut Vec<crate::access::AccessRequest>, r: crate::access::AccessRequest) {
    waiting.push(r);
    let over = waiting.len().saturating_sub(crate::input::MAX_ACCESS_REQUESTS);
    waiting.drain(..over);
}

#[cfg(feature = "accesskit-winit")]
struct Handler(std::sync::Arc<AccessShared>);

#[cfg(feature = "accesskit-winit")]
impl accesskit::ActivationHandler for Handler {
    fn request_initial_tree(&mut self) -> Option<accesskit::TreeUpdate> {
        // The next frame sends it
        self.0.active.store(true, std::sync::atomic::Ordering::SeqCst);
        self.0.wake();
        None
    }
}

#[cfg(feature = "accesskit-winit")]
impl accesskit::ActionHandler for Handler {
    fn do_action(&mut self, request: accesskit::ActionRequest) {
        let r = self.0.runs.lock().unwrap_or_else(|e| e.into_inner()).request(&request);
        if let Some(r) = r {
            push_request(&mut self.0.requests.lock().unwrap_or_else(|e| e.into_inner()), r);
            self.0.wake();
        }
    }
}

#[cfg(feature = "accesskit-winit")]
impl accesskit::DeactivationHandler for Handler {
    fn deactivate_accessibility(&mut self) {
        self.0.active.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

#[cfg(feature = "accesskit-winit")]
impl AccessKitWinit {
    /// The adapter for `window`, which must not have been shown yet.
    pub fn new(event_loop: &winit::event_loop::ActiveEventLoop, window: &winit::window::Window, wake: impl Fn() + Send + Sync + 'static) -> AccessKitWinit {
        let shared = std::sync::Arc::new(AccessShared::default());
        let _ = shared.wake.set(Box::new(wake));
        let adapter = accesskit_winit::Adapter::with_direct_handlers(event_loop, window, Handler(shared.clone()), Handler(shared.clone()), Handler(shared.clone()));
        AccessKitWinit { adapter, shared }
    }

    /// Passes a window event on (focus changes, the window moving).
    pub fn on_window_event(&mut self, window: &winit::window::Window, event: &WindowEvent) {
        self.adapter.process_event(window, event);
    }

    /// Screen readers' requests since the last frame, into the input.
    pub fn add_requests(&self, input: &mut WinitInput) {
        let taken = std::mem::take(&mut *self.shared.requests.lock().unwrap_or_else(|e| e.into_inner()));
        for r in taken {
            input.access_request(r);
        }
    }

    /// Whether a screen reader (or other assistive technology) is listening.
    pub fn is_active(&self) -> bool {
        self.shared.active.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Sends a frame's tree, when something is listening. `origin` is where the UI is drawn in
    /// the window, in points.
    pub fn update(&mut self, out: &FrameOutput, pixels_per_point: f32, origin: crate::geom::Vec2) {
        let shared = &self.shared;
        self.adapter.update_if_active(|| {
            *shared.runs.lock().unwrap_or_else(|e| e.into_inner()) = out.access.text_runs();
            out.access.to_accesskit(pixels_per_point, origin)
        });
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
    fn the_event_loop_waits_for_input_or_the_frame_asked_for_later() {
        use winit::event_loop::ControlFlow;
        let now = std::time::Instant::now();
        let mut out = FrameOutput::default();
        assert_eq!(control_flow(&out, now), ControlFlow::Wait);
        out.repaint_after = Some(0.2501);
        assert_eq!(control_flow(&out, now), ControlFlow::WaitUntil(now + std::time::Duration::from_millis(251)), "never early");
        out.repaint_after = Some(f64::NAN);
        assert_eq!(control_flow(&out, now), ControlFlow::Wait);
        out.repaint_after = Some(-1.0);
        assert_eq!(control_flow(&out, now), ControlFlow::WaitUntil(now));
        out.repaint_after = Some(f64::INFINITY);
        assert!(matches!(control_flow(&out, now), ControlFlow::WaitUntil(_)), "a day at most");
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

    /// A file dropped from another app comes as `Dropped`, where the pointer was last seen.
    #[test]
    fn a_file_dropped_on_the_window_is_given_where_the_pointer_was() {
        let mut w = WinitInput::new(2.0);
        w.on_event(&WindowEvent::CursorMoved { device_id: device(), position: PhysicalPosition::new(100.0, 40.0) });
        assert!(w.on_event(&WindowEvent::DroppedFile("/tmp/a.png".into())));
        let at = Some(crate::geom::vec2(50.0, 20.0));
        assert_eq!(w.take(1.0).events, vec![InputEvent::Dropped { files: vec!["/tmp/a.png".into()], at }]);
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
        // A middle press is no button the UI uses, but counts as a press (a click either side of it
        // is no double click), so it's taken; its release isn't
        assert!(w.on_event(&WindowEvent::MouseInput { device_id: device(), state: ElementState::Pressed, button: MouseButton::Middle }));
        let middle = w.take(1.3);
        assert_eq!(middle.other_presses, 1);
        assert!(!middle.primary.pressed && !middle.primary.released);
        assert!(!w.on_event(&WindowEvent::MouseInput { device_id: device(), state: ElementState::Released, button: MouseButton::Middle }));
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
        // Ctrl+Alt: AltGr on Windows, which types a character; Ctrl and Alt on Linux, a shortcut
        w.on_event(&WindowEvent::ModifiersChanged((ModifiersState::ALT | ModifiersState::CONTROL).into()));
        assert_eq!(w.take(1.2).modifiers.command, !cfg!(target_os = "macos") && !cfg!(target_os = "windows"));
    }

    #[test]
    fn ctrl_alt_is_altgr_only_on_windows() {
        let ctrl_alt = ModifiersState::ALT | ModifiersState::CONTROL;
        // Linux: AltGr is a modifier of its own, so Ctrl+Alt is the command key and Alt
        let linux = modifiers(ctrl_alt, false, false);
        assert!(linux.command && linux.ctrl && linux.alt && is_shortcut(linux));
        // Windows: AltGr comes as Ctrl+Alt, and types
        let windows = modifiers(ctrl_alt, false, true);
        assert!(!windows.command && windows.ctrl && windows.alt);
        if cfg!(target_os = "windows") {
            assert!(!is_shortcut(windows));
        }
        // macOS: Command is the command key, Ctrl+Option isn't it
        assert!(!modifiers(ctrl_alt, true, false).command);
        assert!(modifiers(ModifiersState::SUPER, true, false).command);
        assert_eq!(ALTGR_IS_CTRL_ALT, cfg!(target_os = "windows"));
    }

    #[test]
    fn ctrl_alt_with_a_key_is_a_shortcut_on_linux() {
        let mut w = WinitInput::new(1.0);
        // Ctrl+Alt+S: winit on Linux gives the key's own text, "s"
        mods(&mut w, ModifiersState::ALT | ModifiersState::CONTROL);
        key(&mut w, WKey::Character("s".into()), KeyCode::KeyS, true, Some("s"));
        // On a Russian layout, ы in S's place
        key(&mut w, WKey::Character("ы".into()), KeyCode::KeyS, true, Some("ы"));
        let events: Vec<InputEvent> = std::iter::from_fn(|| w.has_events().then(|| w.take(1.0).events)).flatten().collect();
        if cfg!(target_os = "linux") {
            assert_eq!(events, vec![InputEvent::Key(Key::S), InputEvent::Key(Key::S)], "shortcuts, typing nothing");
        }
    }

    #[test]
    fn a_button_held_as_the_window_loses_focus_is_let_go_where_the_capture_goes_too() {
        let mut w = WinitInput::new(1.0);
        let button = |w: &mut WinitInput, state, button| w.on_event(&WindowEvent::MouseInput { device_id: device(), state, button });
        w.on_event(&WindowEvent::CursorMoved { device_id: device(), position: PhysicalPosition::new(10.0, 10.0) });
        // Both buttons pressed, then another window takes focus and the capture (Windows), and
        // their releases go there
        button(&mut w, ElementState::Pressed, MouseButton::Left);
        button(&mut w, ElementState::Pressed, MouseButton::Right);
        w.take(1.0);
        w.take(1.1);
        w.focus_lost(true);
        // A button change a frame, at no place: the user didn't let go on what's under it
        let primary = w.take(1.2);
        let secondary = w.take(1.21);
        assert!(primary.primary.released && !primary.primary.down && secondary.secondary.released && !secondary.secondary.down, "let go");
        assert_eq!((primary.pointer, secondary.pointer), (None, None));
        assert!(w.take(1.22).pointer.is_some(), "the pointer is where it was after");
        assert!(!w.touched(), "nothing held");
        // Back, and a click: pressed, then released
        w.on_event(&WindowEvent::Focused(true));
        button(&mut w, ElementState::Pressed, MouseButton::Left);
        button(&mut w, ElementState::Released, MouseButton::Left);
        let click = w.take(1.3);
        assert!(click.primary.pressed && click.primary.released && !click.primary.down);
        // A button let go before focus goes isn't let go again
        w.focus_lost(true);
        assert!(!w.has_events());
        // Where the pointer stays grabbed (X11, Wayland, macOS), the real release still comes,
        // and is the one that lets go
        button(&mut w, ElementState::Pressed, MouseButton::Left);
        w.take(1.4);
        w.focus_lost(false);
        assert!(!w.has_events() && w.take(1.5).primary.down, "still held");
        button(&mut w, ElementState::Released, MouseButton::Left);
        let up = w.take(1.6);
        assert!(up.primary.released && !up.primary.down && up.pointer.is_some());
        assert_eq!(LOSES_CAPTURE_WITH_FOCUS, cfg!(target_os = "windows"));
    }

    /// A press on "Delete", then the window loses focus and the capture with the button held:
    /// Delete isn't clicked.
    #[test]
    fn a_button_let_go_for_the_user_clicks_nothing() {
        let mut ctx = crate::context::Context::new();
        let rect = crate::geom::Rect::from_min_size(crate::geom::Vec2::ZERO, crate::geom::vec2(400.0, 300.0));
        let mut clicks = 0;
        let mut frame = |ctx: &mut crate::context::Context, input: UiInput| {
            ctx.run(input, rect, |ui| {
                if ui.button("Delete").clicked() {
                    clicks += 1;
                }
            })
        };
        let p = frame(&mut ctx, UiInput::default()).access.find(crate::access::Role::Button, "Delete").unwrap().rect.center();
        let mut w = WinitInput::new(1.0);
        w.on_event(&WindowEvent::CursorMoved { device_id: device(), position: PhysicalPosition::new(p.x as f64, p.y as f64) });
        w.on_event(&WindowEvent::MouseInput { device_id: device(), state: ElementState::Pressed, button: MouseButton::Left });
        frame(&mut ctx, w.take(1.0));
        w.focus_lost(true);
        let mut t = 1.1;
        while w.has_events() {
            frame(&mut ctx, w.take(t));
            t += 0.1;
        }
        frame(&mut ctx, w.take(t));
        assert_eq!(clicks, 0);
    }

    /// A character typed with no key `Key` names (é, ы on a key in a letter's place on another
    /// layout), then Alt+F before a frame: the Alt is F's, not the character's.
    #[test]
    fn text_typed_alone_keeps_the_modifiers_it_was_typed_with() {
        let mut w = WinitInput::new(1.0);
        w.key_down(None, Some("ы"));
        mods(&mut w, ModifiersState::ALT);
        w.key_down(Some(Key::F), None);
        let typed = w.take(1.0);
        assert_eq!((typed.events, typed.modifiers.alt), (vec![InputEvent::Text("ы".into())], false));
        let alt_f = w.take(1.1);
        assert_eq!((alt_f.events, alt_f.modifiers.alt), (vec![InputEvent::Key(Key::F)], true));
    }

    #[test]
    fn alt_held_while_scrolling_is_no_tap() {
        let alt = || WKey::Named(NamedKey::Alt);
        let mut w = WinitInput::new(1.0);
        key(&mut w, alt(), KeyCode::AltLeft, true, None);
        mods(&mut w, ModifiersState::ALT);
        w.on_event(&WindowEvent::MouseWheel { device_id: device(), delta: MouseScrollDelta::LineDelta(0.0, 1.0), phase: winit::event::TouchPhase::Moved });
        key(&mut w, alt(), KeyCode::AltLeft, false, None);
        mods(&mut w, ModifiersState::empty());
        let mut events = Vec::new();
        while w.has_events() {
            events.extend(w.take(1.0).events);
        }
        assert!(!events.contains(&InputEvent::AltTapped), "{events:?}");
        // Middle-clicked with Alt held: no tap either (the press is only counted, for double clicks)
        key(&mut w, alt(), KeyCode::AltLeft, true, None);
        w.on_event(&WindowEvent::MouseInput { device_id: device(), state: ElementState::Pressed, button: MouseButton::Middle });
        key(&mut w, alt(), KeyCode::AltLeft, false, None);
        let mut events = Vec::new();
        let mut other = 0;
        while w.has_events() {
            let i = w.take(1.0);
            other += i.other_presses;
            events.extend(i.events);
        }
        assert!(!events.contains(&InputEvent::AltTapped), "{events:?}");
        assert_eq!(other, 1);
    }

    #[test]
    fn the_input_method_drops_what_it_composes_when_focus_moves_on_macos() {
        use ImeCall::*;
        // macOS: AppKit is told to drop it, before winit turns the input method off
        assert_eq!(ime_calls(ImeChange::Moved, true), vec![Discard, Allow(false), Allow(true)]);
        assert_eq!(ime_calls(ImeChange::Off, true), vec![Discard, Allow(false)]);
        assert_eq!(ime_calls(ImeChange::On, true), vec![Allow(true)]);
        // Elsewhere off and on drops it
        assert_eq!(ime_calls(ImeChange::Moved, false), vec![Allow(false), Allow(true)]);
        assert_eq!(ime_calls(ImeChange::Off, false), vec![Allow(false)]);
        assert!(ime_calls(ImeChange::Same, true).is_empty());
    }

    /// What winit and the frames give `WinitInput`, in order.
    #[derive(Copy, Clone, Debug)]
    enum Wi {
        Preedit(&'static str),
        Commit(&'static str),
        Enabled,
        Disabled,
        /// A key that reached the window, typing its character.
        Key(char),
        /// A frame ended asking for the input method (`true`) with this widget focused.
        Frame(bool, &'static str),
        /// Takes what came so far, left out of what's checked.
        Take,
    }

    /// Plays `steps` from a text field "a" with the input method on, and gives the events after
    /// the last `Take`.
    fn play(steps: &[Wi]) -> Vec<InputEvent> {
        use winit::event::Ime as W;
        let mut w = WinitInput::new(1.0);
        w.ime_frame(true, Some(Id::new("a")));
        let mut events = Vec::new();
        for step in steps {
            match *step {
                Wi::Preedit(t) => _ = w.on_event(&WindowEvent::Ime(W::Preedit(t.into(), None))),
                Wi::Commit(t) => _ = w.on_event(&WindowEvent::Ime(W::Commit(t.into()))),
                Wi::Enabled => _ = w.on_event(&WindowEvent::Ime(W::Enabled)),
                Wi::Disabled => _ = w.on_event(&WindowEvent::Ime(W::Disabled)),
                Wi::Key(c) => {
                    let code = if c == 'a' { KeyCode::KeyA } else { KeyCode::KeyB };
                    let typed = c.to_string();
                    key(&mut w, WKey::Character(typed.as_str().into()), code, true, Some(&typed));
                }
                Wi::Frame(on, focused) => _ = w.ime_frame(on, Some(Id::new(focused))),
                Wi::Take => {
                    while w.has_events() {
                        w.take(1.0);
                    }
                    events.clear();
                    continue;
                }
            }
            while w.has_events() {
                events.extend(w.take(1.0).events);
            }
        }
        events
    }

    #[test]
    fn what_the_input_method_sends_for_a_field_left_never_reaches_the_next() {
        use Wi::*;
        let ime = InputEvent::Ime;
        // What was composed is cleared after what waits, as focus leaves it
        let clear = || ime(Ime::Preedit { text: String::new(), cursor: None });
        // Each ordering winit gives, from composing in field "a" to typing after focus moved on.
        // (Wayland: winit says Disabled and Enabled as it turns the text input off and on, and the
        // input method's commit for "a" comes after both)
        let cases: &[(&str, &[Wi], Vec<InputEvent>)] = &[
            ("Wayland: IBus Hangul commits as it's deactivated, after the text input is on again", &[Preedit("하"), Take, Frame(true, "b"), Disabled, Enabled, Preedit(""), Commit("하"), Commit("a")], vec![clear(), ime(Ime::Disabled), ime(Ime::Enabled), ime(Ime::Commit("a".into()))]),
            ("turned off while composing (Tab to a button)", &[Preedit("하"), Take, Frame(false, "button"), Disabled, Preedit(""), Commit("하")], vec![clear(), ime(Ime::Disabled)]),
            ("a key reaches the window before the input method's late commit", &[Preedit("하"), Take, Frame(true, "b"), Key('a'), Commit("하")], vec![clear(), InputEvent::Key(crate::input::Key::A), InputEvent::Text("a".into())]),
            ("one that drops it, then an on-screen keyboard types into b", &[Preedit("하"), Take, Frame(true, "b"), Preedit(""), Commit("x")], vec![clear(), ime(Ime::Commit("x".into()))]),
            ("one that drops it, then composing anew in b", &[Preedit("하"), Take, Frame(true, "b"), Preedit("ㄱ")], vec![clear(), ime(Ime::Preedit { text: "ㄱ".into(), cursor: None })]),
            ("nothing composed holds nothing back", &[Commit("가"), Take, Frame(true, "b"), Commit("가")], vec![ime(Ime::Commit("가".into()))]),
        ];
        for (name, steps, want) in cases {
            assert_eq!(&play(steps), want, "{name}");
        }
    }

    /// Composing "ㅎ" in field "a", then a click on field "b", and the input method's next
    /// preedit, all before a frame: that preedit waits behind the click and reaches "b", and the
    /// input method's empty one after the reset is dropped as stale, so "b" is cleared after it.
    #[test]
    fn a_preedit_waiting_behind_a_click_that_moves_focus_is_cleared_after() {
        use winit::event::Ime as W;
        let mut w = WinitInput::new(1.0);
        w.ime_frame(true, Some(Id::new("a")));
        w.on_event(&WindowEvent::Ime(W::Preedit("ㅎ".into(), None)));
        w.take(1.0);
        w.on_event(&WindowEvent::MouseInput { device_id: device(), state: ElementState::Pressed, button: MouseButton::Left });
        w.on_event(&WindowEvent::MouseInput { device_id: device(), state: ElementState::Released, button: MouseButton::Left });
        w.on_event(&WindowEvent::Ime(W::Preedit("ㅎ".into(), None)));
        // The click's frame focuses "b"
        assert!(w.take(1.1).primary.pressed);
        w.ime_frame(true, Some(Id::new("b")));
        // The reset's empty preedit
        w.on_event(&WindowEvent::Ime(W::Preedit(String::new(), None)));
        let events: Vec<InputEvent> = std::iter::from_fn(|| w.has_events().then(|| w.take(1.2).events)).flatten().collect();
        let pre = |t: &str| InputEvent::Ime(Ime::Preedit { text: t.into(), cursor: None });
        assert_eq!(events, vec![pre("ㅎ"), pre("")]);
    }

    #[test]
    fn keys_are_known_by_their_meaning_or_else_where_they_are() {
        let ch = |s: &str| WKey::Character(s.into());
        assert_eq!(key_of(&ch("s"), PhysicalKey::Code(KeyCode::KeyS), false), Some(Key::S));
        assert_eq!(key_of(&ch("S"), PhysicalKey::Code(KeyCode::KeyS), false), Some(Key::S));
        // Ctrl+S on a Russian layout: the key's letter is ы, its place is S
        assert_eq!(key_of(&ch("ы"), PhysicalKey::Code(KeyCode::KeyS), true), Some(Key::S));
        assert_eq!(key_of(&ch("ы"), PhysicalKey::Code(KeyCode::KeyS), false), None, "typed, not a shortcut");
        // € typed with AltGr+E on a German layout, @ with AltGr+Q: no E or Q key
        assert_eq!(key_of(&ch("€"), PhysicalKey::Code(KeyCode::KeyE), false), None);
        assert_eq!(key_of(&ch("@"), PhysicalKey::Code(KeyCode::KeyQ), false), None);
        // On a French layout the key in the US A's place types q: it's Q
        assert_eq!(key_of(&ch("q"), PhysicalKey::Code(KeyCode::KeyA), true), Some(Key::Q));
        assert_eq!(key_of(&WKey::Named(NamedKey::F5), PhysicalKey::Code(KeyCode::F5), false), Some(Key::F5));
        assert_eq!(key_of(&WKey::Named(NamedKey::PageDown), PhysicalKey::Code(KeyCode::PageDown), false), Some(Key::PageDown));
        assert_eq!(key_of(&ch("7"), PhysicalKey::Code(KeyCode::Numpad7), false), Some(Key::Num7));
        assert_eq!(key_of(&WKey::Named(NamedKey::Shift), PhysicalKey::Code(KeyCode::ShiftLeft), true), None);
    }

    #[test]
    fn input_methods_compose_with_carets_in_characters() {
        let mut w = WinitInput::new(1.0);
        w.on_event(&WindowEvent::Ime(winit::event::Ime::Preedit("你好".into(), Some((3, 3)))));
        w.on_event(&WindowEvent::Ime(winit::event::Ime::Commit("你好".into())));
        assert_eq!(w.take(1.0).events, vec![
            InputEvent::Ime(Ime::Preedit { text: "你好".into(), cursor: Some((1, 1)) }),
            InputEvent::Ime(Ime::Commit("你好".into())),
        ]);
    }

    #[test]
    fn the_control_key_is_known_on_every_platform() {
        let mut w = WinitInput::new(1.0);
        w.on_event(&WindowEvent::ModifiersChanged(ModifiersState::CONTROL.into()));
        assert!(w.take(1.0).modifiers.ctrl);
    }

    #[test]
    fn a_shortcut_between_frames_keeps_its_modifiers_in_a_frame_of_its_own() {
        let mut w = WinitInput::new(1.0);
        let mods = |w: &mut WinitInput, m: ModifiersState| w.on_event(&WindowEvent::ModifiersChanged(m.into()));
        // The command key is Ctrl, or Command on macOS
        let command = if cfg!(target_os = "macos") { ModifiersState::SUPER } else { ModifiersState::CONTROL };
        // "a", then Ctrl+C pressed and let go, all before the next frame
        w.key_down(Some(Key::A), Some("a"));
        mods(&mut w, command);
        w.key_down(Some(Key::C), Some("c"));
        mods(&mut w, ModifiersState::empty());
        assert!(w.has_events());
        let first = w.take(1.0);
        assert_eq!(first.events, vec![InputEvent::Key(Key::A), InputEvent::Text("a".into())]);
        assert!(!first.modifiers.command);
        assert!(w.touched(), "another frame is wanted");
        let second = w.take(1.1);
        assert_eq!(second.events, vec![InputEvent::Key(Key::C)], "Ctrl+C types nothing");
        assert!(second.modifiers.command, "and keeps its Ctrl");
        assert!(!w.has_events());
    }

    #[test]
    fn a_click_after_a_shortcut_has_the_modifiers_held_when_clicked() {
        let mut w = WinitInput::new(1.0);
        let mods = |w: &mut WinitInput, m: ModifiersState| w.on_event(&WindowEvent::ModifiersChanged(m.into()));
        let click = |w: &mut WinitInput, state| w.on_event(&WindowEvent::MouseInput { device_id: device(), state, button: MouseButton::Left });
        // The command key is Ctrl, or Command on macOS
        let command = if cfg!(target_os = "macos") { ModifiersState::SUPER } else { ModifiersState::CONTROL };
        // Ctrl+C, Ctrl let go, then a plain click, all before the next frame
        mods(&mut w, command);
        w.key_down(Some(Key::C), Some("c"));
        mods(&mut w, ModifiersState::empty());
        click(&mut w, ElementState::Pressed);
        click(&mut w, ElementState::Released);
        let first = w.take(1.0);
        assert_eq!((first.events, first.modifiers.command, first.primary.pressed), (vec![InputEvent::Key(Key::C)], true, false));
        let second = w.take(1.1);
        assert!(second.primary.pressed && second.primary.released, "the click, in a frame of its own");
        assert!(!second.modifiers.command, "not a Ctrl+click");
        // Ctrl held for a click and the wheel, and let go before the frame: they keep it
        mods(&mut w, command);
        click(&mut w, ElementState::Pressed);
        w.on_event(&WindowEvent::MouseWheel { device_id: device(), delta: MouseScrollDelta::LineDelta(0.0, 1.0), phase: winit::event::TouchPhase::Moved });
        mods(&mut w, ModifiersState::empty());
        let held = w.take(1.2);
        assert!(held.primary.pressed && held.modifiers.command, "a Ctrl+click");
        let wheel = w.take(1.3);
        assert!(wheel.modifiers.command && wheel.wheel == crate::geom::vec2(0.0, 40.0), "and Ctrl+wheel, after the press has run");
        assert!(!w.take(1.4).modifiers.command);
    }

    #[test]
    fn typing_before_a_click_runs_before_it_moves_focus() {
        let mut w = WinitInput::new(1.0);
        let click = |w: &mut WinitInput, state| w.on_event(&WindowEvent::MouseInput { device_id: device(), state, button: MouseButton::Left });
        // "a", then a click on another field, then "b", all before the next frame
        w.key_down(Some(Key::A), Some("a"));
        click(&mut w, ElementState::Pressed);
        click(&mut w, ElementState::Released);
        w.key_down(Some(Key::B), Some("b"));
        let typed = w.take(1.0);
        assert_eq!(typed.events, vec![InputEvent::Key(Key::A), InputEvent::Text("a".into())]);
        assert!(!typed.primary.pressed, "into the field focused before the click");
        let clicked = w.take(1.1);
        assert!(clicked.primary.pressed && clicked.primary.released && clicked.events.is_empty());
        assert_eq!(w.take(1.2).events, vec![InputEvent::Key(Key::B), InputEvent::Text("b".into())], "then into the field clicked");
    }

    #[test]
    fn a_double_click_before_a_frame_is_two_clicks() {
        let mut w = WinitInput::new(1.0);
        let click = |w: &mut WinitInput, state| w.on_event(&WindowEvent::MouseInput { device_id: device(), state, button: MouseButton::Left });
        for _ in 0..2 {
            click(&mut w, ElementState::Pressed);
            click(&mut w, ElementState::Released);
        }
        for t in [1.0, 1.1] {
            let b = w.take(t).primary;
            assert!(b.pressed && b.released, "a click a frame");
        }
        assert!(!w.has_events());
    }

    #[test]
    fn text_pasted_after_its_shortcuts_frame_comes_before_what_was_typed_next() {
        let mut w = WinitInput::new(1.0);
        let command = if cfg!(target_os = "macos") { ModifiersState::SUPER } else { ModifiersState::CONTROL };
        w.on_event(&WindowEvent::ModifiersChanged(command.into()));
        w.key_down(Some(Key::V), Some("v"));
        w.on_event(&WindowEvent::ModifiersChanged(ModifiersState::empty().into()));
        w.key_down(Some(Key::X), Some("x"));
        assert_eq!(w.take(1.0).events, vec![InputEvent::Key(Key::V)]);
        // The app sees Ctrl+V in that frame and reads its clipboard
        w.paste("pasted".into());
        assert_eq!(w.take(1.1).events, vec![InputEvent::Paste("pasted".into())]);
        assert_eq!(w.take(1.2).events, vec![InputEvent::Key(Key::X), InputEvent::Text("x".into())]);
    }

    /// The clipboard is pasted after the paste shortcut's frame, but not when the widget focused
    /// took the shortcut as a key (a terminal's Ctrl+V went to its program, and was pasted too).
    #[test]
    fn the_clipboard_is_wanted_after_the_paste_shortcut_unless_it_was_a_key() {
        let mut w = WinitInput::new(1.0);
        let command = if cfg!(target_os = "macos") { ModifiersState::SUPER } else { ModifiersState::CONTROL };
        let pasting = FrameOutput::default();
        let a_key = FrameOutput { paste_is_key: true, ..Default::default() };
        w.on_event(&WindowEvent::ModifiersChanged(command.into()));
        w.key_down(Some(Key::V), Some("v"));
        w.take(1.0);
        assert!(w.wants_paste(&pasting), "pasted");
        assert!(!w.wants_paste(&a_key), "taken as a key");
        w.key_down(Some(Key::X), Some("x"));
        w.take(1.1);
        assert!(!w.wants_paste(&pasting), "only after the shortcut's frame");
    }

    #[test]
    fn a_click_hits_where_the_pointer_was_when_clicked() {
        let mut w = WinitInput::new(1.0);
        let at = |w: &mut WinitInput, x: f64, y: f64| w.on_event(&WindowEvent::CursorMoved { device_id: device(), position: PhysicalPosition::new(x, y) });
        let click = |w: &mut WinitInput, state| w.on_event(&WindowEvent::MouseInput { device_id: device(), state, button: MouseButton::Left });
        // Clicked at A, then moved to B, before the next frame
        at(&mut w, 10.0, 10.0);
        click(&mut w, ElementState::Pressed);
        click(&mut w, ElementState::Released);
        at(&mut w, 200.0, 50.0);
        let clicked = w.take(1.0);
        assert!(clicked.primary.pressed && clicked.primary.released);
        assert_eq!(clicked.pointer, Some(vec2(10.0, 10.0)), "on A");
        assert_eq!(w.take(1.1).pointer, Some(vec2(200.0, 50.0)), "then at B");
        // Pressed at A and let go at B: each where it happened, a frame each
        at(&mut w, 10.0, 10.0);
        click(&mut w, ElementState::Pressed);
        at(&mut w, 200.0, 50.0);
        click(&mut w, ElementState::Released);
        let down = w.take(1.2);
        assert!(down.primary.pressed && !down.primary.released && down.pointer == Some(vec2(10.0, 10.0)));
        let up = w.take(1.3);
        assert!(up.primary.released && up.pointer == Some(vec2(200.0, 50.0)));
        // Clicked, then the pointer left the window
        click(&mut w, ElementState::Pressed);
        click(&mut w, ElementState::Released);
        w.on_event(&WindowEvent::CursorLeft { device_id: device() });
        let clicked = w.take(1.4);
        assert!(clicked.primary.pressed && clicked.pointer == Some(vec2(200.0, 50.0)), "the click still has its place");
        assert_eq!(w.take(1.5).pointer, None);
    }

    /// A real key event, through `keyboard`.
    fn key(w: &mut WinitInput, logical: WKey, code: KeyCode, pressed: bool, text: Option<&str>) {
        let state = if pressed { ElementState::Pressed } else { ElementState::Released };
        w.keyboard(&logical, PhysicalKey::Code(code), state, false, false, text);
    }

    /// A key held, repeated by the system, through `keyboard`.
    fn repeat(w: &mut WinitInput, logical: WKey, code: KeyCode, text: Option<&str>) {
        w.keyboard(&logical, PhysicalKey::Code(code), ElementState::Pressed, true, false, text);
    }

    /// A key held repeats faster than frames: one repeat waits at most, its text with it, so it
    /// stops soon after it's let go.
    #[test]
    fn a_key_repeating_faster_than_frames_has_one_repeat_waiting() {
        let mut w = WinitInput::new(1.0);
        let x = || WKey::Character("x".into());
        key(&mut w, x(), KeyCode::KeyX, true, Some("x"));
        for _ in 0..20 {
            repeat(&mut w, x(), KeyCode::KeyX, Some("x"));
        }
        key(&mut w, x(), KeyCode::KeyX, false, None);
        let frames: Vec<Vec<InputEvent>> = std::iter::from_fn(|| w.has_events().then(|| w.take(1.0).events)).collect();
        let typed = vec![InputEvent::Key(Key::X), InputEvent::Text("x".into())];
        assert_eq!(frames, vec![typed.clone(), typed]);
    }

    /// A key held from before Alt goes down, repeating while Alt is held: Alt+key, no tap.
    #[test]
    fn alt_with_a_key_repeating_is_no_tap() {
        let alt = || WKey::Named(NamedKey::Alt);
        let a = || WKey::Character("a".into());
        let mut w = WinitInput::new(1.0);
        key(&mut w, a(), KeyCode::KeyA, true, Some("a"));
        key(&mut w, alt(), KeyCode::AltLeft, true, None);
        mods(&mut w, ModifiersState::ALT);
        repeat(&mut w, a(), KeyCode::KeyA, Some("a"));
        key(&mut w, alt(), KeyCode::AltLeft, false, None);
        mods(&mut w, ModifiersState::empty());
        let events: Vec<InputEvent> = std::iter::from_fn(|| w.has_events().then(|| w.take(1.0).events)).flatten().collect();
        assert!(!events.contains(&InputEvent::AltTapped), "{events:?}");
    }

    fn mods(w: &mut WinitInput, m: ModifiersState) {
        w.on_event(&WindowEvent::ModifiersChanged(m.into()));
    }

    #[test]
    fn alt_tapped_alone_between_frames_is_an_event() {
        let alt = || WKey::Named(NamedKey::Alt);
        let mut w = WinitInput::new(1.0);
        key(&mut w, alt(), KeyCode::AltLeft, true, None);
        mods(&mut w, ModifiersState::ALT);
        key(&mut w, alt(), KeyCode::AltLeft, false, None);
        mods(&mut w, ModifiersState::empty());
        assert_eq!(w.take(1.0).events, vec![InputEvent::AltTapped]);
        key(&mut w, alt(), KeyCode::AltLeft, true, None);
        mods(&mut w, ModifiersState::ALT);
        key(&mut w, WKey::Character("f".into()), KeyCode::KeyF, true, Some("f"));
        key(&mut w, alt(), KeyCode::AltLeft, false, None);
        mods(&mut w, ModifiersState::empty());
        let events = w.take(1.1).events;
        assert!(!events.contains(&InputEvent::AltTapped), "Alt+F isn't a tap: {events:?}");
    }

    #[test]
    fn alt_let_go_while_shift_is_held_is_still_let_go() {
        let alt = || WKey::Named(NamedKey::Alt);
        let mut w = WinitInput::new(1.0);
        // Alt, then Shift; Alt let go first, which with Shift held is xkb's Meta_L, unnamed
        key(&mut w, alt(), KeyCode::AltLeft, true, None);
        mods(&mut w, ModifiersState::ALT);
        key(&mut w, WKey::Named(NamedKey::Shift), KeyCode::ShiftLeft, true, None);
        mods(&mut w, ModifiersState::ALT | ModifiersState::SHIFT);
        key(&mut w, WKey::Unidentified(winit::keyboard::NativeKey::Xkb(0xffe7)), KeyCode::AltLeft, false, None);
        mods(&mut w, ModifiersState::SHIFT);
        key(&mut w, WKey::Named(NamedKey::Shift), KeyCode::ShiftLeft, false, None);
        mods(&mut w, ModifiersState::empty());
        assert!(!w.take(1.0).events.contains(&InputEvent::AltTapped), "Alt+Shift isn't a tap");
        // A tap after it is one
        key(&mut w, alt(), KeyCode::AltLeft, true, None);
        mods(&mut w, ModifiersState::ALT);
        key(&mut w, alt(), KeyCode::AltLeft, false, None);
        mods(&mut w, ModifiersState::empty());
        let events: Vec<_> = std::iter::from_fn(|| w.has_events().then(|| w.take(1.1).events)).flatten().collect();
        assert_eq!(events, vec![InputEvent::AltTapped]);
    }

    #[test]
    fn alt_held_as_the_window_loses_or_gains_focus_is_no_tap() {
        let alt = || WKey::Named(NamedKey::Alt);
        let mut w = WinitInput::new(1.0);
        // Alt+Tab to another window: the window manager takes Tab, and winit says no modifier is
        // held before saying focus went
        key(&mut w, alt(), KeyCode::AltLeft, true, None);
        mods(&mut w, ModifiersState::ALT);
        mods(&mut w, ModifiersState::empty());
        w.on_event(&WindowEvent::Focused(false));
        assert!(w.take(1.0).events.is_empty(), "leaving isn't a tap");
        // Back with Alt+Tab: X11 makes up a press for the Alt held, and Alt is let go here
        w.on_event(&WindowEvent::Focused(true));
        w.keyboard(&alt(), PhysicalKey::Code(KeyCode::AltLeft), ElementState::Pressed, false, true, None);
        mods(&mut w, ModifiersState::ALT);
        key(&mut w, alt(), KeyCode::AltLeft, false, None);
        mods(&mut w, ModifiersState::empty());
        assert!(w.take(1.1).events.is_empty(), "coming back isn't one either");
    }

    #[test]
    fn keys_held_as_the_window_gains_focus_are_not_pressed() {
        let mut w = WinitInput::new(1.0);
        // Enter brought the window up from a launcher, and is still down as it gains focus
        w.on_event(&WindowEvent::Focused(true));
        assert!(!w.keyboard(&WKey::Named(NamedKey::Enter), PhysicalKey::Code(KeyCode::Enter), ElementState::Pressed, false, true, Some("\r")));
        // Super+1 did, typing nothing into the field focused
        assert!(!w.keyboard(&WKey::Character("1".into()), PhysicalKey::Code(KeyCode::Digit1), ElementState::Pressed, false, true, Some("1")));
        assert!(w.take(1.0).events.is_empty());
        // A real press is the UI's
        key(&mut w, WKey::Character("1".into()), KeyCode::Digit1, true, Some("1"));
        assert_eq!(w.take(1.1).events, vec![InputEvent::Key(Key::Num1), InputEvent::Text("1".into())]);
    }

    #[test]
    fn text_typed_with_alt_is_a_shortcut_but_not_with_windows_altgr_or_option() {
        let mut w = WinitInput::new(1.0);
        // Alt+V: winit on Linux and Windows still gives the key's text, "v"
        mods(&mut w, ModifiersState::ALT);
        key(&mut w, WKey::Character("v".into()), KeyCode::KeyV, true, Some("v"));
        let events = w.take(1.0).events;
        if cfg!(target_os = "macos") {
            assert_eq!(events, vec![InputEvent::Key(Key::V), InputEvent::Text("v".into())], "Option types");
        } else {
            assert_eq!(events, vec![InputEvent::Key(Key::V)], "a shortcut, typing nothing");
        }
        // Alt+М on a Russian layout is still the key in V's place
        key(&mut w, WKey::Character("м".into()), KeyCode::KeyV, true, Some("м"));
        let events = w.take(1.1).events;
        if !cfg!(target_os = "macos") {
            assert_eq!(events, vec![InputEvent::Key(Key::V)]);
        }
        // AltGr+Q on Windows (Ctrl+Alt) types @
        mods(&mut w, ModifiersState::ALT | ModifiersState::CONTROL);
        key(&mut w, WKey::Character("@".into()), KeyCode::KeyQ, true, Some("@"));
        let events = w.take(1.2).events;
        if cfg!(target_os = "windows") {
            assert_eq!(events, vec![InputEvent::Text("@".into())]);
        }
    }

    #[test]
    fn screen_reader_requests_waiting_for_a_frame_are_capped() {
        use crate::access::{AccessAction, AccessRequest};
        let req = |n: usize| AccessRequest { target: Id::new(n), action: AccessAction::Focus };
        // On AccessKit's thread, while no frame runs
        let mut waiting = Vec::new();
        for n in 0..1000 {
            push_request(&mut waiting, req(n));
        }
        assert_eq!(waiting, (1000 - crate::input::MAX_ACCESS_REQUESTS..1000).map(req).collect::<Vec<_>>(), "the newest");
        // And in the input, waiting for frames
        let mut w = WinitInput::new(1.0);
        for n in 0..1000 {
            w.access_request(req(n));
        }
        let mut asked = Vec::new();
        while w.has_events() {
            asked.extend(w.take(1.0).events);
        }
        assert_eq!(asked.len(), crate::input::MAX_ACCESS_REQUESTS, "a frame each, the newest");
    }

    #[test]
    fn what_follows_a_tab_waits_for_the_next_frame() {
        let mut w = WinitInput::new(1.0);
        w.key_down(Some(Key::Tab), None);
        w.key_down(Some(Key::N), Some("n"));
        assert_eq!(w.take(1.0).events, vec![InputEvent::Key(Key::Tab)]);
        assert_eq!(w.take(1.1).events, vec![InputEvent::Key(Key::N), InputEvent::Text("n".into())], "typed into the field focused next");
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

    /// The wheel turned over A, then the pointer moved over B, before the next frame: the frame
    /// has the wheel where it turned, so A scrolls, not B.
    #[test]
    fn the_wheel_turns_where_the_pointer_was_when_it_turned() {
        let mut w = WinitInput::new(1.0);
        let at = |w: &mut WinitInput, x: f64, y: f64| w.on_event(&WindowEvent::CursorMoved { device_id: device(), position: PhysicalPosition::new(x, y) });
        at(&mut w, 10.0, 10.0);
        w.on_event(&WindowEvent::MouseWheel { device_id: device(), delta: MouseScrollDelta::LineDelta(0.0, -3.0), phase: winit::event::TouchPhase::Moved });
        at(&mut w, 200.0, 50.0);
        let turned = w.take(1.0);
        assert_eq!((turned.pointer, turned.wheel), (Some(vec2(10.0, 10.0)), vec2(0.0, -120.0)), "over A");
        let after = w.take(1.1);
        assert_eq!((after.pointer, after.wheel), (Some(vec2(200.0, 50.0)), vec2(0.0, 0.0)), "then at B");
        // Turned over A, then over B: a frame each, where each turned
        at(&mut w, 10.0, 10.0);
        w.on_event(&WindowEvent::MouseWheel { device_id: device(), delta: MouseScrollDelta::LineDelta(0.0, 1.0), phase: winit::event::TouchPhase::Moved });
        at(&mut w, 200.0, 50.0);
        w.on_event(&WindowEvent::MouseWheel { device_id: device(), delta: MouseScrollDelta::LineDelta(0.0, 2.0), phase: winit::event::TouchPhase::Moved });
        let a = w.take(1.2);
        let b = w.take(1.3);
        assert_eq!([(a.pointer, a.wheel), (b.pointer, b.wheel)], [(Some(vec2(10.0, 10.0)), vec2(0.0, 40.0)), (Some(vec2(200.0, 50.0)), vec2(0.0, 80.0))]);
    }

    /// Keys typed before a frame have a frame each, with their own text; an input method's
    /// commit after a key is a frame of its own too, as it may be for what that key focuses.
    #[test]
    fn keys_typed_before_a_frame_have_a_frame_each() {
        use winit::event::Ime as W;
        let mut w = WinitInput::new(1.0);
        key(&mut w, WKey::Named(NamedKey::ArrowDown), KeyCode::ArrowDown, true, None);
        key(&mut w, WKey::Named(NamedKey::ArrowDown), KeyCode::ArrowDown, true, None);
        key(&mut w, WKey::Character("x".into()), KeyCode::KeyX, true, Some("x"));
        w.on_event(&WindowEvent::Ime(W::Commit("你".into())));
        let frames: Vec<Vec<InputEvent>> = std::iter::from_fn(|| w.has_events().then(|| w.take(1.0).events)).collect();
        assert_eq!(frames, vec![
            vec![InputEvent::Key(Key::Down)],
            vec![InputEvent::Key(Key::Down)],
            vec![InputEvent::Key(Key::X), InputEvent::Text("x".into())],
            vec![InputEvent::Ime(Ime::Commit("你".into()))],
        ]);
    }

    /// What happens before a frame, in the order a frame's input given whole is put through
    /// the queue (`InputQueue::frame`): the buttons, then the wheel, then keys, then the rest.
    #[derive(Clone, Default)]
    struct Step {
        time: f64,
        /// The pointer is on the field (else on "Open").
        on_field: bool,
        /// Buttons going down or up: (primary, down).
        buttons: Vec<(bool, bool)>,
        /// When each button change came, before the frame (none: at `time`).
        came: Vec<f64>,
        /// Middle clicks, after `buttons`.
        middle: u32,
        wheel: f32,
        /// The modifiers held through the step.
        modifiers: ModifiersState,
        /// Keys: the key (None for text typed alone), its text, and whether it's a repeat.
        keys: Vec<(Option<Key>, Option<&'static str>, bool)>,
        /// What comes after the keys.
        extra: Vec<Extra>,
    }

    /// Other input in a step.
    #[derive(Clone)]
    enum Extra {
        AltTapped,
        /// The paste shortcut (the step's modifiers hold the command key), and the clipboard's
        /// text it pastes.
        Paste(&'static str),
        /// The input method composing (its caret at the end), and committing.
        Preedit(&'static str),
        Commit(&'static str),
        /// A screen reader's request, for "Open" (else the field).
        Access(bool, crate::access::AccessAction),
    }

    /// The command key in winit's modifiers.
    fn command_key() -> ModifiersState {
        if cfg!(target_os = "macos") { ModifiersState::SUPER } else { ModifiersState::CONTROL }
    }

    /// What a frame's widgets saw: its input (where the pointer was, for a frame whose buttons
    /// changed or wheel turned, and when its buttons changed, and its modifiers, for a frame
    /// with any of those or a key or typed text), "Open" clicked, double clicked and clicked
    /// with the secondary button, and the field's text.
    #[derive(Debug, PartialEq)]
    struct Seen {
        events: Vec<InputEvent>,
        primary: crate::input::ButtonState,
        secondary: crate::input::ButtonState,
        wheel: crate::geom::Vec2,
        at: Option<Option<crate::geom::Vec2>>,
        click_time: Option<f64>,
        modifiers: Option<crate::input::Modifiers>,
        open: (bool, bool, bool),
        field: String,
    }

    /// A UI with "Open" and a field, run a frame at a time.
    struct App {
        ctx: crate::context::Context,
        field: String,
    }

    impl App {
        fn new() -> App {
            let mut ctx = crate::context::Context::new();
            ctx.fonts.set_system_fonts(false);
            App { ctx, field: String::new() }
        }

        fn frame(&mut self, input: UiInput) -> (Seen, crate::context::FrameOutput) {
            let rect = crate::geom::Rect::from_min_size(crate::geom::Vec2::ZERO, crate::geom::vec2(400.0, 300.0));
            let mut seen = None;
            let field = &mut self.field;
            let out = self.ctx.run(input, rect, |ui| {
                // (The input before widgets take their keys from it)
                let i = ui.ctx().input();
                let clicked = i.primary.pressed || i.primary.released || i.secondary.pressed || i.secondary.released;
                let changed = clicked || i.wheel != crate::geom::Vec2::ZERO;
                let typed = i.events.iter().any(|e| matches!(e, InputEvent::Key(_) | InputEvent::Text(_)));
                let mut s = Seen {
                    events: i.events.clone(),
                    primary: i.primary,
                    secondary: i.secondary,
                    wheel: i.wheel,
                    at: changed.then_some(i.pointer),
                    click_time: clicked.then(|| i.click_time()),
                    modifiers: (changed || typed).then_some(i.modifiers),
                    open: Default::default(),
                    field: String::new(),
                };
                let r = ui.button("Open");
                ui.text_edit(field, "Name");
                (s.open, s.field) = ((r.clicked(), r.double_clicked, r.secondary_clicked), field.clone());
                seen = Some(s);
            });
            (seen.unwrap(), out)
        }

        /// Where "Open" and the field are, and their ids.
        fn places(&mut self) -> ((crate::geom::Vec2, Id), (crate::geom::Vec2, Id)) {
            let out = self.frame(UiInput::default()).1;
            let at = |role, label| out.access.find(role, label).map(|n| (n.rect.center(), n.id)).unwrap();
            (at(crate::access::Role::Button, "Open"), at(crate::access::Role::TextInput, "Name"))
        }
    }

    /// Steps 1/64 s apart from `from`, with nothing in them, for what waits to be taken.
    fn drain(steps: &mut Vec<Step>, frames: usize) {
        let last = steps.last().unwrap().time;
        steps.extend((1..=frames).map(|n| Step { time: last + n as f64 / 64.0, on_field: true, ..Default::default() }));
    }

    /// Clicks, keys typed faster than frames, a key repeating, text typed alone, the wheel, a
    /// fast double click whose second press comes in the frame the first click's release does,
    /// both buttons clicked before one frame, and a click with a key: 1/16 s apart, then
    /// frames 1/64 s apart; then the clicks again with nothing waiting, and a click with the
    /// wheel. Then a click whose press and release came at different times before its frame,
    /// keys with the modifiers changing between them while they wait, the paste shortcut with
    /// a key after it, the input method, Alt tapped, a screen reader's requests and more keys
    /// than `MAX_HELD_KEYS` typed at once; a double click whose first click is in one frame
    /// and second in two; and last a click of each button and Alt tapped in each of many
    /// frames, so more than `MAX_HELD_FRAMES` frames would wait.
    fn steps() -> Vec<Step> {
        use crate::access::AccessAction;
        let s = |n: f64| n / 16.0;
        let u = |n: f64| n / 64.0;
        let key = |k: Key, t: &'static str| (Some(k), Some(t), false);
        let mut steps = vec![
            Step { time: s(1.0), on_field: true, buttons: vec![(true, true), (true, false)], ..Default::default() },
            Step { time: s(2.0), on_field: true, keys: vec![key(Key::A, "a"), key(Key::B, "b"), key(Key::C, "c")], ..Default::default() },
            Step { time: s(3.0), on_field: true, keys: vec![(Some(Key::Backspace), None, false), (Some(Key::Backspace), None, true), (Some(Key::Backspace), None, true)], ..Default::default() },
            Step { time: s(4.0), on_field: true, wheel: -40.0, ..Default::default() },
            Step { time: s(5.0), on_field: true, keys: vec![(None, Some("é"), false)], ..Default::default() },
            Step { time: s(6.0), buttons: vec![(true, true)], ..Default::default() },
            Step { time: s(7.0), buttons: vec![(true, false), (true, true)], ..Default::default() },
            Step { time: s(8.0), buttons: vec![(true, false)], ..Default::default() },
            Step { time: 2.0, buttons: vec![(true, true), (true, false), (false, true), (false, false)], ..Default::default() },
            Step { time: 2.0 + s(1.0), on_field: true, buttons: vec![(true, true), (true, false)], keys: vec![(Some(Key::Tab), None, false)], ..Default::default() },
        ];
        drain(&mut steps, 39);
        // The same with nothing waiting, and a click with the wheel
        steps.extend([
            Step { time: 3.0, buttons: vec![(true, true)], ..Default::default() },
            Step { time: 3.0 + s(1.0), buttons: vec![(true, false), (true, true)], ..Default::default() },
            Step { time: 3.0 + s(2.0), buttons: vec![(true, false)], ..Default::default() },
            Step { time: 4.0, buttons: vec![(true, true), (true, false), (false, true), (false, false)], ..Default::default() },
            Step { time: 5.0, on_field: true, buttons: vec![(true, true), (true, false)], wheel: -40.0, ..Default::default() },
        ]);
        drain(&mut steps, 39);
        // Events at their own times, the modifiers changing, the paste shortcut, the input
        // method, Alt, a screen reader, and the bound on keys
        let shift = ModifiersState::SHIFT;
        let left = (Some(Key::Left), None, false);
        steps.extend([
            Step { time: 6.0, on_field: true, buttons: vec![(true, true), (true, false)], came: vec![6.0 - u(3.0), 6.0 - u(1.0)], ..Default::default() },
            Step { time: 6.0 + u(1.0), on_field: true, keys: vec![key(Key::X, "x"), key(Key::Y, "y"), key(Key::Z, "z")], ..Default::default() },
            Step { time: 6.0 + u(2.0), on_field: true, modifiers: shift, keys: vec![left, left], ..Default::default() },
            Step { time: 6.0 + u(3.0), on_field: true, keys: vec![key(Key::Q, "q")], ..Default::default() },
            Step { time: 6.0 + u(4.0), on_field: true, modifiers: command_key(), extra: vec![Extra::Paste("P")], ..Default::default() },
            Step { time: 6.0 + u(5.0), on_field: true, keys: vec![key(Key::R, "r")], ..Default::default() },
            Step { time: 6.0 + u(6.0), on_field: true, extra: vec![Extra::Preedit("ㅎ"), Extra::Preedit("하"), Extra::Commit("한")], ..Default::default() },
            Step { time: 6.0 + u(7.0), extra: vec![Extra::AltTapped], ..Default::default() },
            Step { time: 6.0 + u(8.0), extra: vec![Extra::Access(true, AccessAction::Click), Extra::Access(false, AccessAction::Focus)], ..Default::default() },
            Step { time: 6.0 + u(9.0), on_field: true, keys: vec![key(Key::K, "k"); crate::input::MAX_HELD_KEYS + 8], ..Default::default() },
        ]);
        drain(&mut steps, 80);
        // A double click by its presses, 0.3125 s apart, though its releases reach frames 0.4375 s apart
        steps.extend([
            Step { time: 8.0 + u(9.0), buttons: vec![(true, true), (true, false)], came: vec![8.0, 8.0 + u(8.0)], ..Default::default() },
            Step { time: 8.0 + u(21.0), buttons: vec![(true, true)], came: vec![8.0 + u(20.0)], ..Default::default() },
            Step { time: 8.0 + u(29.0), buttons: vec![(true, false)], came: vec![8.0 + u(28.0)], ..Default::default() },
        ]);
        drain(&mut steps, 4);
        // Three frames' events a frame: past `MAX_HELD_FRAMES`, those that would start another
        // are dropped
        steps.extend((0..crate::input::MAX_HELD_FRAMES / 2 + 10).map(|n| Step {
            time: 9.0 + u(n as f64),
            buttons: vec![(true, true), (true, false), (false, true), (false, false)],
            extra: vec![Extra::AltTapped],
            ..Default::default()
        }));
        drain(&mut steps, 2 * crate::input::MAX_HELD_FRAMES);
        // A click, a middle click and a click, quickly: not a double click
        steps.extend([
            Step { time: 15.0, buttons: vec![(true, true), (true, false)], ..Default::default() },
            Step { time: 15.0 + u(4.0), middle: 1, ..Default::default() },
            Step { time: 15.0 + u(8.0), buttons: vec![(true, true), (true, false)], ..Default::default() },
        ]);
        drain(&mut steps, 2);
        steps
    }

    /// `steps` given to a context as a `UiInput` a frame, as a host builds them.
    fn steps_given_whole(steps: &[Step]) -> Vec<Seen> {
        let mut app = App::new();
        let ((open, open_id), (field, field_id)) = app.places();
        let mut b = [crate::input::ButtonState::default(); 2];
        let mut seen = Vec::new();
        for step in steps {
            for &(primary, down) in &step.buttons {
                b[usize::from(!primary)].change(down);
            }
            let mut events = Vec::new();
            let mut key_repeats = Vec::new();
            for &(k, t, repeat) in &step.keys {
                if let Some(k) = k {
                    if repeat {
                        key_repeats.push(events.len());
                    }
                    events.push(InputEvent::Key(k));
                }
                events.extend(t.map(|t| InputEvent::Text(t.into())));
            }
            for e in &step.extra {
                match e {
                    Extra::AltTapped => events.push(InputEvent::AltTapped),
                    Extra::Paste(t) => events.extend([InputEvent::Key(Key::V), InputEvent::Paste(t.to_string())]),
                    Extra::Preedit(t) => events.push(InputEvent::Ime(Ime::Preedit { text: t.to_string(), cursor: Some((1, 1)) })),
                    Extra::Commit(t) => events.push(InputEvent::Ime(Ime::Commit(t.to_string()))),
                    Extra::Access(on_open, action) => events.push(InputEvent::Access(crate::access::AccessRequest { target: if *on_open { open_id } else { field_id }, action: action.clone() })),
                }
            }
            let pointer = Some(if step.on_field { field } else { open });
            let modifiers = modifiers(step.modifiers, cfg!(target_os = "macos"), ALTGR_IS_CTRL_ALT);
            let button_time = step.came.first().copied();
            seen.push(app.frame(UiInput { pointer, primary: b[0], secondary: b[1], wheel: crate::geom::vec2(0.0, step.wheel), modifiers, events, key_repeats, time: step.time, button_time, other_presses: step.middle, ..Default::default() }).0);
            for b in &mut b {
                (b.pressed, b.released) = (false, false);
            }
        }
        seen
    }

    /// Fed what a frame's input given whole would be, through an adapter and a context, the
    /// widgets see the same, frame by frame: the same events, buttons, wheel, pointer, modifiers
    /// and click times (`InputQueue`'s promise), and so the same text typed and clicks counted.
    /// (Popup surfaces are the host's, not winit's: they're tested with input given whole.)
    #[test]
    fn input_through_the_adapter_is_seen_as_input_given_whole() {
        use winit::event::Ime as W;
        let steps = steps();
        let whole = steps_given_whole(&steps);
        let mut app = App::new();
        let ((open, open_id), (field, field_id)) = app.places();
        let mut w = WinitInput::new(1.0);
        let base = std::time::Instant::now();
        let at = |t: f64| base + std::time::Duration::from_secs_f64(t);
        w.take_at(0.0, at(0.0));
        let mut clipboard = None;
        let mut seen = Vec::new();
        for step in &steps {
            let now = at(step.time);
            let p = if step.on_field { field } else { open };
            let first = step.came.first().map_or(now, |&t| at(t));
            w.on_event_at(&WindowEvent::ModifiersChanged(step.modifiers.into()), first);
            w.on_event_at(&WindowEvent::CursorMoved { device_id: device(), position: PhysicalPosition::new(p.x as f64, p.y as f64) }, first);
            for (i, &(primary, down)) in step.buttons.iter().enumerate() {
                let state = if down { ElementState::Pressed } else { ElementState::Released };
                let button = if primary { MouseButton::Left } else { MouseButton::Right };
                w.on_event_at(&WindowEvent::MouseInput { device_id: device(), state, button }, step.came.get(i).map_or(now, |&t| at(t)));
            }
            for _ in 0..step.middle {
                for state in [ElementState::Pressed, ElementState::Released] {
                    w.on_event_at(&WindowEvent::MouseInput { device_id: device(), state, button: MouseButton::Middle }, now);
                }
            }
            if step.wheel != 0.0 {
                w.on_event_at(&WindowEvent::MouseWheel { device_id: device(), delta: MouseScrollDelta::LineDelta(0.0, step.wheel / 40.0), phase: winit::event::TouchPhase::Moved }, now);
            }
            for &(k, t, repeat) in &step.keys {
                w.key_input(k, t, repeat);
            }
            for e in &step.extra {
                match e {
                    Extra::AltTapped => {
                        key(&mut w, WKey::Named(NamedKey::Alt), KeyCode::AltLeft, true, None);
                        w.on_event_at(&WindowEvent::ModifiersChanged((step.modifiers | ModifiersState::ALT).into()), now);
                        key(&mut w, WKey::Named(NamedKey::Alt), KeyCode::AltLeft, false, None);
                        w.on_event_at(&WindowEvent::ModifiersChanged(step.modifiers.into()), now);
                    }
                    Extra::Paste(t) => {
                        key(&mut w, WKey::Character("v".into()), KeyCode::KeyV, true, Some("v"));
                        clipboard = Some(t.to_string());
                    }
                    Extra::Preedit(t) => _ = w.on_event_at(&WindowEvent::Ime(W::Preedit(t.to_string(), Some((t.len(), t.len())))), now),
                    Extra::Commit(t) => _ = w.on_event_at(&WindowEvent::Ime(W::Commit(t.to_string())), now),
                    Extra::Access(on_open, action) => w.access_request(crate::access::AccessRequest { target: if *on_open { open_id } else { field_id }, action: action.clone() }),
                }
            }
            let (s, out) = app.frame(w.take_at(step.time, now));
            seen.push(s);
            // The clipboard read after the shortcut's frame
            if w.wants_paste(&out) {
                w.paste(clipboard.take().unwrap());
            }
        }
        assert_eq!(seen.len(), whole.len());
        for (n, (seen, whole)) in seen.iter().zip(&whole).enumerate() {
            assert_eq!(seen, whole, "frame {n} at {}", steps[n].time);
        }
        // What they saw: the text typed (the second repeat dropped), and the double clicks,
        // timed by when their presses and releases came, the first though it ran frames later
        let before = |t: f64| seen.iter().zip(&steps).filter(move |(_, step)| step.time < t).map(|(s, _)| s);
        assert_eq!(before(6.0).next_back().unwrap().field, "aé");
        let doubles: Vec<_> = before(9.0).filter(|s| s.open.1).map(|s| s.click_time.unwrap()).collect();
        assert_eq!(doubles, [7.0 / 16.0, 3.0625, 8.4375]);
        let ran = seen.iter().position(|s| s.open.1).unwrap();
        assert!(steps[ran].time > 8.0 / 16.0, "it waited behind the keys");
        assert_eq!(before(6.0).filter(|s| s.open.2).count(), 2, "the secondary clicks");
        // The keys with Shift selected two letters, which q replaced; pasted text came before the
        // key after the shortcut, the input method's text after them, and keys past the bound
        // were dropped
        let typed = before(8.0).next_back().unwrap().field.clone();
        assert!(typed.starts_with("aéxqPr한k"), "{typed}");
        assert!(typed.len() < "aéxqPr한".len() + crate::input::MAX_HELD_KEYS + 8, "keys past the bound dropped: {typed}");
        let events = |e: &InputEvent| before(8.0).flat_map(|s| s.events.iter()).filter(|x| *x == e).count();
        assert_eq!((events(&InputEvent::AltTapped), events(&InputEvent::Paste("P".into()))), (1, 1));
        assert!(before(8.0).any(|s| s.open.0 && s.at.is_none()), "the screen reader's click");
        // Frames past the bound were dropped: fewer clicks than were made
        let made = crate::input::MAX_HELD_FRAMES / 2 + 10;
        let last = seen.iter().zip(&steps).filter(|(_, step)| step.time >= 9.0).map(|(s, _)| s).collect::<Vec<_>>();
        let counts = (last.iter().filter(|s| s.open.0).count(), last.iter().filter(|s| s.open.2).count(), last.iter().filter(|s| s.events.contains(&InputEvent::AltTapped)).count());
        assert!(counts.0 + counts.1 + counts.2 < 3 * made, "{counts:?} of {made} each");
        // A middle click between two clicks starts the count again, as GDK and Windows count
        let after = seen.iter().zip(&steps).filter(|(_, step)| step.time >= 15.0).map(|(s, _)| s.open).collect::<Vec<_>>();
        assert_eq!(after.iter().filter(|o| o.0).count(), 2);
        assert!(!after.iter().any(|o| o.1), "no double click");
    }

    /// Clicks waiting behind keys are timed by when they came, not by the frames that take
    /// them: two half a second apart aren't a double click when frames then come quickly, and
    /// two a tenth of a second apart are one when frames then come slowly.
    #[test]
    fn clicks_that_waited_are_double_clicks_by_when_they_came() {
        let run = |gap: f64, frames: &[f64]| {
            let mut app = App::new();
            let ((open, _), _) = app.places();
            let mut w = WinitInput::new(1.0);
            let base = std::time::Instant::now();
            let at = |t: f64| base + std::time::Duration::from_secs_f64(t);
            w.on_event_at(&WindowEvent::CursorMoved { device_id: device(), position: PhysicalPosition::new(open.x as f64, open.y as f64) }, at(0.0));
            for k in [Key::A, Key::B, Key::C] {
                w.key_down(Some(k), None);
            }
            let mut doubles = Vec::new();
            doubles.push(app.frame(w.take_at(0.0, at(0.0))).0.open);
            for t in [gap, 2.0 * gap] {
                for state in [ElementState::Pressed, ElementState::Released] {
                    w.on_event_at(&WindowEvent::MouseInput { device_id: device(), state, button: MouseButton::Left }, at(t));
                }
                doubles.push(app.frame(w.take_at(t, at(t))).0.open);
            }
            for &t in frames {
                doubles.push(app.frame(w.take_at(t, at(t))).0.open);
            }
            doubles.into_iter().filter(|o| o.0).map(|o| o.1).collect::<Vec<_>>()
        };
        assert_eq!(run(0.5, &[1.0 + 1.0 / 64.0, 1.0 + 2.0 / 64.0]), [false, false], "half a second apart");
        assert_eq!(run(0.125, &[1.0, 2.0]), [false, true], "an eighth of a second apart");
    }
}
