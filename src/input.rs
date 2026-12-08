//! Input for one frame. Fill a `UiInput` from your window events (the `winit` feature has an
//! adapter) and pass it to `Context::begin_frame`.

use crate::geom::Vec2;

/// A key on the keyboard, by what it means in the user's layout (Ctrl+S is `S` wherever the S
/// key is). Apps see every key press as an `InputEvent::Key`, so shortcuts come through
/// `UiInput` (see `Ui::shortcut`); typed characters also come as `InputEvent::Text`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    Backspace,
    Delete,
    Enter,
    Escape,
    Tab,
    Space,
    /// The menu key (beside the right Ctrl on many keyboards).
    ContextMenu,
    A,
    B,
    C,
    D,
    E,
    F,
    G,
    H,
    I,
    J,
    K,
    L,
    M,
    N,
    O,
    P,
    Q,
    R,
    S,
    T,
    U,
    V,
    W,
    X,
    Y,
    Z,
    Num0,
    Num1,
    Num2,
    Num3,
    Num4,
    Num5,
    Num6,
    Num7,
    Num8,
    Num9,
    F1,
    F2,
    F3,
    F4,
    F5,
    F6,
    F7,
    F8,
    F9,
    F10,
    F11,
    F12,
    F13,
    F14,
    F15,
    F16,
    F17,
    F18,
    F19,
    F20,
    F21,
    F22,
    F23,
    F24,
    /// `-`
    Minus,
    /// `=` (and `+` with Shift on most layouts: Ctrl+= zooms in)
    Equals,
    /// `+` where it has a key of its own (the keypad's)
    Plus,
    /// `,`
    Comma,
    /// `.`
    Period,
    /// `/`
    Slash,
    /// `\`
    Backslash,
    /// `;`
    Semicolon,
    /// `'`
    Quote,
    /// `` ` ``
    Backquote,
    /// `[`
    BracketLeft,
    /// `]`
    BracketRight,
}

impl Key {
    /// The key a character is typed with (letters either case, digits and the punctuation
    /// above), or None.
    pub fn from_char(c: char) -> Option<Key> {
        const LETTERS: [Key; 26] = [Key::A, Key::B, Key::C, Key::D, Key::E, Key::F, Key::G, Key::H, Key::I, Key::J, Key::K, Key::L, Key::M, Key::N, Key::O, Key::P, Key::Q, Key::R, Key::S, Key::T, Key::U, Key::V, Key::W, Key::X, Key::Y, Key::Z];
        const DIGITS: [Key; 10] = [Key::Num0, Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9];
        Some(match c {
            'a'..='z' => LETTERS[c as usize - 'a' as usize],
            'A'..='Z' => LETTERS[c as usize - 'A' as usize],
            '0'..='9' => DIGITS[c as usize - '0' as usize],
            ' ' => Key::Space,
            '-' => Key::Minus,
            '=' => Key::Equals,
            '+' => Key::Plus,
            ',' => Key::Comma,
            '.' => Key::Period,
            '/' => Key::Slash,
            '\\' => Key::Backslash,
            ';' => Key::Semicolon,
            '\'' => Key::Quote,
            '`' => Key::Backquote,
            '[' => Key::BracketLeft,
            ']' => Key::BracketRight,
            _ => return None,
        })
    }

    /// Function key `n` (1 to 24), or None.
    pub fn function(n: u8) -> Option<Key> {
        const F: [Key; 24] = [Key::F1, Key::F2, Key::F3, Key::F4, Key::F5, Key::F6, Key::F7, Key::F8, Key::F9, Key::F10, Key::F11, Key::F12, Key::F13, Key::F14, Key::F15, Key::F16, Key::F17, Key::F18, Key::F19, Key::F20, Key::F21, Key::F22, Key::F23, Key::F24];
        F.get((n as usize).checked_sub(1)?).copied()
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Modifiers {
    pub shift: bool,
    /// Control (Command on macOS): the key shortcuts use.
    pub command: bool,
    pub alt: bool,
    /// The Control key itself, on every platform (Ctrl+Tab on macOS too).
    pub ctrl: bool,
}

impl Modifiers {
    pub const NONE: Modifiers = Modifiers { shift: false, command: false, alt: false, ctrl: false };
    /// Ctrl (Command on macOS) alone.
    pub const COMMAND: Modifiers = Modifiers { shift: false, command: true, alt: false, ctrl: false };
    pub const SHIFT: Modifiers = Modifiers { shift: true, command: false, alt: false, ctrl: false };
    pub const ALT: Modifiers = Modifiers { shift: false, command: false, alt: true, ctrl: false };
    /// Ctrl (Command on macOS) with Shift.
    pub const COMMAND_SHIFT: Modifiers = Modifiers { shift: true, command: true, alt: false, ctrl: false };

    /// Whether these match `want` for a shortcut: the same Shift, command and Alt. (Ctrl is the
    /// command key except on macOS, so it only counts when `want` asks for it.)
    pub fn matches(&self, want: Modifiers) -> bool {
        self.shift == want.shift && self.command == want.command && self.alt == want.alt && (!want.ctrl || self.ctrl)
    }
}

/// What an input method (IME) is doing: composing text for a language typed in several keys
/// (Chinese, Japanese, Korean, accents on some layouts).
#[derive(Clone, Debug, PartialEq)]
pub enum Ime {
    /// The input method was turned on for the window.
    Enabled,
    /// Text being composed, not yet typed: shown in the field, underlined. `cursor` is the
    /// caret (or selection) in it, in characters; None hides the caret. Empty text ends the
    /// composing without typing anything.
    Preedit { text: String, cursor: Option<(usize, usize)> },
    /// The composed text, typed.
    Commit(String),
    /// The input method was turned off.
    Disabled,
}

/// What became of the input method after a frame (`ImeFocus::frame`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ImeChange {
    /// As it was.
    Same,
    /// A text field took focus: turn the input method on.
    On,
    /// No text field has focus: turn it off.
    Off,
    /// Focus went straight from one text field to another: reset the input method (drop what
    /// it's composing), or the text composed in one is typed into the other.
    Moved,
}

/// Which text field the input method is for, frame to frame, for an input adapter to turn it on,
/// off, and reset it when focus moves from one text field straight to another.
#[derive(Copy, Clone, Debug, Default)]
pub struct ImeFocus {
    on: bool,
    field: Option<crate::context::Id>,
}

impl ImeFocus {
    /// A frame ended: `on` when it asked for the input method (`FrameOutput::ime`), and the
    /// widget focused after it (`Context::focused`; after a Tab, already the next one).
    pub fn frame(&mut self, on: bool, focused: Option<crate::context::Id>) -> ImeChange {
        let change = match (self.on, on) {
            (false, false) => ImeChange::Same,
            (false, true) => ImeChange::On,
            (true, false) => ImeChange::Off,
            (true, true) if focused != self.field => ImeChange::Moved,
            (true, true) => ImeChange::Same,
        };
        self.on = on;
        self.field = focused.filter(|_| on);
        change
    }

    /// Whether the input method is on.
    pub fn is_on(&self) -> bool {
        self.on
    }
}

/// Keeps what an input method types or composes late, for a text field that no longer has focus,
/// out of the widget that has it now. Every input adapter uses it: give it, in the order they
/// happen, the focused text target changing or the input method being turned off
/// (`target_changed`), the adapter's own reset of the input method (`resetting`), and each
/// preedit and commit the input method sends, and pass on only those it says to.
///
/// The rule: when the target changes or the input method is turned off while a preedit is shown
/// (`composing`), the input method may still type or show what it was composing, during the
/// reset (a synchronous one) or after it (IBus answers a reset on a later turn of the main loop,
/// Hangul by typing what it composed; on Wayland the text input is disabled and enabled again
/// before the input method commits what it held). So from then on every preedit and commit is
/// dropped, until the first of these:
/// - a commit during the adapter's reset: the reset's own flush, dropped;
/// - after it, a commit of exactly the text that was shown: the flush answered late, dropped;
/// - any other commit: the input method dropped what it composed, and this is typed for the new
///   target (by an on-screen keyboard, or a key typed through it), passed on;
/// - a preedit that isn't empty: composing anew for the new target, passed on.
///
/// Empty preedits meanwhile only clear what was shown, and are dropped. Then on, everything is
/// passed on again. Keys are no re-arm point: a key handed to the input method after the reset
/// still reaches the adapter before the input method's answer to the reset (IBus handles the reset
/// first, and answers on a later turn of the main loop), and on Wayland, or with an on-screen
/// keyboard, the keys an input method takes never reach the window. The one cost: after an input
/// method that dropped what it composed, the new target's first commit is dropped when it's the
/// very text that was shown and comes with no preedit before it.
#[derive(Clone, Debug, Default)]
pub struct ImeGuard {
    /// The preedit shown now (empty for none).
    shown: String,
    /// What was shown when the target changed, while the input method may still type it.
    stale: Option<String>,
    /// The adapter is resetting the input method: whatever it sends meanwhile is the reset's.
    resetting: bool,
}

impl ImeGuard {
    /// The focused text target changed (straight to another text field, or to a widget that
    /// isn't one), or the input method was turned off. Before the adapter resets it.
    ///
    /// Returns true when a preedit was shown: the adapter then adds an empty preedit after the
    /// events waiting (or `Ime::Disabled`, turned off). A preedit passed on before the change may
    /// still wait behind the click or key that moved focus, and reach the field focused now; the
    /// input method's own empty preedit after the reset is dropped as stale, so nothing else
    /// would clear it there.
    pub fn target_changed(&mut self) -> bool {
        if self.shown.is_empty() {
            return false;
        }
        self.stale = Some(std::mem::take(&mut self.shown));
        true
    }

    /// The adapter is resetting the input method (`on` until the reset returns).
    pub fn resetting(&mut self, on: bool) {
        self.resetting = on;
    }

    /// The input method's preedit changed to `text`: whether to pass it on.
    pub fn preedit(&mut self, text: &str) -> bool {
        if self.resetting || (self.stale.is_some() && text.is_empty()) {
            return false;
        }
        self.stale = None;
        self.shown = text.to_string();
        true
    }

    /// The input method typed `text`: whether to pass it on (ask `composing` first, to know
    /// whether it ends composing).
    pub fn commit(&mut self, text: &str) -> bool {
        if self.resetting {
            self.stale = None;
            self.shown.clear();
            return false;
        }
        if self.stale.take().is_some_and(|flush| flush == text) {
            return false;
        }
        self.shown.clear();
        true
    }

    /// A preedit passed on is shown now (ended by a commit or an empty preedit).
    pub fn composing(&self) -> bool {
        !self.shown.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum InputEvent {
    /// A key press (repeats included).
    Key(Key),
    /// Typed text (already composed by the platform).
    Text(String),
    /// Text pasted from the clipboard.
    Paste(String),
    /// The input method composing text (see `Ime`). A focused text field shows it and types
    /// what's committed.
    Ime(Ime),
    /// An assistive technology (a screen reader) asking a widget to do something.
    Access(crate::access::AccessRequest),
    /// Alt was pressed and let go with nothing else pressed meanwhile (it reaches the menu bar).
    /// Input adapters find it with `AltTap`, as the press and release can both come between two
    /// frames.
    AltTapped,
    /// Files dragged in from another app (a file manager) and let go over the window: their
    /// paths, and where they were let go in UI points (None when the window system doesn't
    /// say). Widgets take them with `Ui::take_dropped_files`.
    Dropped { files: Vec<std::path::PathBuf>, at: Option<Vec2> },
}

/// Tells when Alt is tapped alone (`InputEvent::AltTapped`), for an input adapter: give it the
/// Alt key's own presses and releases (real ones: not a window system's made-up presses for keys
/// held as the window gains focus), say when anything else is pressed, and when keyboard focus
/// comes or goes. Changes of modifiers alone aren't used: a window system reports Alt let go as
/// the window loses focus (Alt+Tab to another window), which is no tap.
#[derive(Copy, Clone, Debug, Default)]
pub struct AltTap {
    /// Alt is down (a press seen, its release not yet).
    down: bool,
    /// Alt went down with no other modifier, and nothing else has been pressed since.
    alone: bool,
}

impl AltTap {
    /// The Alt key went down, with `others` (Shift, Ctrl, the command key) held. A repeat while
    /// it's held changes nothing.
    pub fn alt_pressed(&mut self, others: bool) {
        if !self.down {
            self.down = true;
            self.alone = !others;
        }
    }

    /// The Alt key went up: true when it was tapped alone.
    pub fn alt_released(&mut self) -> bool {
        self.down = false;
        std::mem::take(&mut self.alone)
    }

    /// Something other than Alt was pressed (a key, another modifier, a mouse button): Alt held
    /// now isn't a tap.
    pub fn other_pressed(&mut self) {
        self.alone = false;
    }

    /// Keyboard focus came into the window or left it: an Alt held across that isn't a tap, and
    /// its release may go elsewhere.
    pub fn focus_changed(&mut self) {
        *self = AltTap::default();
    }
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

impl ButtonState {
    /// The button went down or up (saying what it already is changes nothing), for an input
    /// adapter.
    pub fn change(&mut self, down: bool) {
        if down && !self.down {
            self.pressed = true;
        }
        if !down && self.down {
            self.released = true;
        }
        self.down = down;
    }
}

/// A frame's input. Its events may hold several key presses: `Context::begin_frame` takes them
/// a frame each, as `InputQueue` gives them.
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
    /// When this frame's button changes happened, on `time`'s clock, for changes that waited
    /// for a frame (in `InputQueue`, behind other events or slow frames); None for now (`time`).
    /// Double clicks are timed by it (`click_time`), so a click that waited is neither taken
    /// for a double click with the next nor kept from being one.
    pub button_time: Option<f64>,
    /// The pointer is over a popup's own surface (with `Context::set_separate_popups`): the
    /// popup's id and where on it, from its top left. It's the frame's pointer this frame (in
    /// place of `pointer`), and only that popup's widgets see it.
    pub popup_pointer: Option<(crate::context::Id, Vec2)>,
    /// Which of `events` are key presses of a key held, repeating (indexes into `events`; empty
    /// for none). A host whose platform marks repeats names them here, so that while frames run
    /// slower than a key repeats, at most one repeat waits, as an adapter's queue does
    /// (`InputQueue::key_repeat`). A key not named is a press of its own, which always waits
    /// (within `MAX_HELD_KEYS`): the same letter typed twice is two presses.
    pub key_repeats: Vec<usize>,
    /// Presses this frame of mouse buttons Fabric UI doesn't use (the middle button, back,
    /// forward). They do nothing but count as presses: one between two clicks keeps them from
    /// being a double click, as GDK and Windows count clicks (`Memory::presses`).
    pub other_presses: u32,
}

impl UiInput {
    /// The pointer, buttons and time without the events (cheap to copy).
    pub(crate) fn clone_state(&self) -> UiInput {
        UiInput { pointer: self.pointer, primary: self.primary, secondary: self.secondary, wheel: self.wheel, modifiers: self.modifiers, events: Vec::new(), time: self.time, button_time: self.button_time, popup_pointer: self.popup_pointer, key_repeats: Vec::new(), other_presses: self.other_presses }
    }

    /// When this frame's button changes happened (`button_time`), for counting double and
    /// triple clicks: `time` when they didn't wait, or the time given isn't a number or is
    /// after `time`.
    pub fn click_time(&self) -> f64 {
        self.button_time.filter(|t| t.is_finite() && *t <= self.time).unwrap_or(self.time)
    }

    /// Whether this input is one frame's as it is: `InputQueue` would split it into none
    /// other (no events, at most one button changed, not let go and pressed again, and no
    /// wheel movement with a button change). Other buttons' presses come after the button
    /// changes (`InputQueue::frame`), so they're counted the same in one frame.
    pub(crate) fn is_one_frame(&self) -> bool {
        let changed = |b: &ButtonState| b.pressed || b.released;
        let again = |b: &ButtonState| b.pressed && b.released && b.down;
        let buttons = usize::from(changed(&self.primary)) + usize::from(changed(&self.secondary));
        self.events.is_empty() && buttons <= 1 && !again(&self.primary) && !again(&self.secondary) && (buttons == 0 || self.wheel == Vec2::ZERO)
    }

    /// Clears the per-frame parts (pressed / released flags, wheel, events) after a frame,
    /// keeping what's held (button down, pointer, modifiers).
    pub fn end_frame(&mut self) {
        for b in [&mut self.primary, &mut self.secondary] {
            b.pressed = false;
            b.released = false;
        }
        self.wheel = Vec2::ZERO;
        self.button_time = None;
        self.events.clear();
        self.key_repeats.clear();
        self.other_presses = 0;
    }
}

/// The most the wheel moves in a frame, each way, in points (a million: far past any page).
pub(crate) const MAX_WHEEL: f32 = 1e6;

/// Wheel movement made sane: each way at most `MAX_WHEEL`, and none when it isn't a number
/// (one infinite or NaN turn would otherwise leave every scroll offset it reaches one).
pub(crate) fn sane_wheel(v: Vec2) -> Vec2 {
    let f = |x: f32| if x.is_finite() { x.clamp(-MAX_WHEEL, MAX_WHEEL) } else { 0.0 };
    Vec2 { x: f(v.x), y: f(v.y) }
}

/// A paste shortcut: Ctrl+V (Command+V on macOS), or with Shift too, which terminals paste with
/// and other apps use to paste plain text (all Fabric UI pastes). Ctrl+Alt+V is another shortcut.
pub fn is_paste_shortcut(key: Key, modifiers: Modifiers) -> bool {
    key == Key::V && (modifiers.matches(Modifiers::COMMAND) || modifiers.matches(Modifiers::COMMAND_SHIFT))
}

/// A paste whose clipboard text is awaited (`InputQueue::wants_paste`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct PasteId(u64);

/// Where the pointer was when a button changed or the wheel turned: in the window (None outside
/// it), and on a popup's own surface (`UiInput::popup_pointer`).
#[derive(Copy, Clone, Debug, PartialEq)]
struct At {
    pointer: Option<Vec2>,
    popup: Option<(crate::context::Id, Vec2)>,
}

impl At {
    fn window(pointer: Option<Vec2>) -> At {
        At { pointer, popup: None }
    }
}

/// Events for one frame, and the modifiers its keys, typed text, clicks and wheel movement had.
#[derive(Default, Debug)]
struct Batch {
    /// Set by its first key, typed text, button change or wheel movement.
    modifiers: Option<Modifiers>,
    events: Vec<InputEvent>,
    /// Mouse buttons going down (true) or up: the primary when the first is true.
    buttons: Vec<(bool, bool)>,
    /// Presses of buttons Fabric UI doesn't use (`UiInput::other_presses`), before any of
    /// `buttons`.
    other_presses: u32,
    /// Where the pointer was when its button changed, which the frame sees in place of where
    /// it is now, so a click hits what it was on.
    click_at: Option<At>,
    /// When its first button change happened, when that's known (`UiInput::button_time`).
    time: Option<f64>,
    wheel: Vec2,
    /// Where the pointer was when the wheel turned, which the frame sees in place of where it
    /// is now, so what was under it scrolls.
    wheel_at: Option<At>,
    /// Where the pointer was last known (its last button change or wheel turn before it) when
    /// it began with a button held: with no place of its own, a frame waiting before another
    /// button change sees it there, not where the pointer went after that change (with the
    /// button held, a drag that never happened).
    held_at: Option<At>,
    /// Ends with an event that may move focus: Tab, a screen reader's request, Alt tapped.
    ends: bool,
    /// Ends with the paste shortcut.
    paste: bool,
    /// Its key is a repeat (`InputQueue::key_repeat`).
    repeat: bool,
}

/// What an event is, for where it goes (see `InputQueue`).
#[derive(Copy, Clone, PartialEq)]
enum Kind {
    /// A key press, with the modifiers it had: one a frame.
    Key,
    /// Typed text, with the modifiers it had.
    Text,
    /// Wheel movement, with the modifiers it had and the pointer where it turned.
    Wheel { at: At },
    Button { primary: bool, down: bool, at: At },
    /// A press of a button Fabric UI doesn't use: it only counts, before any button change of
    /// its frame.
    OtherPress,
    /// May move focus as its frame begins or while it runs (a screen reader's request, Alt
    /// tapped): a frame of its own.
    Alone,
    /// The input method's, pasted text: no modifiers of its own.
    Other,
}

impl Batch {
    fn is_empty(&self) -> bool {
        self.events.is_empty() && self.buttons.is_empty() && self.other_presses == 0 && self.wheel == Vec2::ZERO && !self.ends && !self.paste
    }

    fn has_key(&self) -> bool {
        self.events.iter().any(|e| matches!(e, InputEvent::Key(_)))
    }

    /// Whether an event of `kind`, with `modifiers` held, goes in this batch: `own` when it's
    /// the text or input method's event of the key last added, which is this batch's.
    fn fits(&self, kind: Kind, modifiers: Modifiers, own: bool) -> bool {
        // (Nothing joins pasted text: what came after it may have been waiting when the
        // clipboard answered, in frames of its own, or not)
        if self.ends || self.paste || matches!(self.events.last(), Some(InputEvent::Paste(_))) {
            return false;
        }
        if kind.has_modifiers() && self.modifiers.is_some_and(|m| m != modifiers) {
            return false;
        }
        match kind {
            Kind::Button { down: true, .. } | Kind::Alone => self.is_empty(),
            Kind::Button { primary, down: false, at } => self.is_empty() || (self.buttons == [(primary, true)] && self.click_at == Some(at)),
            // (Keys, text and the input method's events never share a frame with wheel movement,
            // either way round: widgets take them in their own order, not the order they came)
            // (Nor does a key join text or the input method's events with no key of their own:
            // a key may move focus as its frame runs, and they're for the widget focused before)
            Kind::Key => self.buttons.is_empty() && self.events.is_empty() && self.wheel_at.is_none(),
            Kind::Wheel { at } => self.buttons.is_empty() && self.events.is_empty() && self.wheel_at.is_none_or(|w| w == at),
            Kind::Text | Kind::Other => self.buttons.is_empty() && self.wheel_at.is_none() && (own || !self.has_key()),
            Kind::OtherPress => self.buttons.is_empty(),
        }
    }
}

impl Kind {
    fn has_modifiers(self) -> bool {
        matches!(self, Kind::Key | Kind::Text | Kind::Wheel { .. } | Kind::Button { .. })
    }
}

/// The most key presses that wait for frames (see `InputQueue`).
pub const MAX_HELD_KEYS: usize = 32;

/// The most screen reader requests that wait for frames (see `InputQueue`).
pub const MAX_ACCESS_REQUESTS: usize = 64;

/// The most frames' events that wait (see `InputQueue`): past it, an event that would start
/// another frame is dropped, but for the release of a button down.
pub const MAX_HELD_FRAMES: usize = 128;

/// Input events waiting for frames, for an input adapter (`winit_input`, Fabric GTK's), and for
/// `Context::begin_frame`, which puts a frame's input given whole (`UiInput`) through one of its
/// own, by the same rules (`frame`). So a frame sees the same input whether it came from an
/// adapter or straight from a host.
///
/// **What a frame takes.** Events reach the UI in the order they happened, while they can come
/// faster than frames, and a frame sees its events as one set: one set of modifiers, a pressed
/// and a released flag a button with no order between them and the keys, and focus moving at
/// its start (a screen reader's request) or its end (Tab). So a frame ends wherever an event
/// could change where the next one goes, or where one before it went:
///
/// - before each key press but the first: most widgets take one press of a key a frame
///   (`consume_key`), and many keys move focus or act on what's focused (Escape, Enter and the
///   arrows in a menu, a popup or a list). A key's own text and input method events, given
///   right after it (`key_text`, `key_ime`), share its frame; text and input method events with
///   no key of their own (`text`, `push`) never share a frame with a key, either way round: they
///   may be for the widget focused once the key has run, or for the one focused before a key
///   that moves focus as its frame runs (Escape on a menu bar title, Enter on a menu item);
/// - around any event that may move focus. Tab ends its frame (focus moves as it ends). A
///   screen reader's request has a frame of its own, as Focus and Blur move focus as the frame
///   begins, ahead of what came before them, and Click runs what it clicks, which may; so does
///   Alt tapped, which moves focus to the menu bar or back as the bar runs;
/// - after the paste shortcut, whose clipboard text is pasted next, before anything that
///   follows it (`wants_paste`), and after pasted text: the clipboard answers whenever it does,
///   so what follows may be waiting in frames of its own by then, or not;
/// - around a mouse button change, which can move focus, open or close something, or (a second
///   press) be a double click: it has a frame of its own, but for a press's release at the same
///   place with nothing between them (a click). A press of a button Fabric UI doesn't use
///   (`other_press`) only counts, for double clicks, so it never shares a frame with a button
///   change;
/// - where the modifiers change between events that carry them: keys, typed text (`text`, with
///   the modifiers it was typed with, so a character typed alone isn't taken as typed with the
///   Alt of a shortcut after it), button changes and wheel movement;
/// - where the wheel turns with the pointer somewhere else: the frame sees the pointer where
///   the wheel turned (as a click's), so what was under it scrolls;
/// - between wheel movement and a key, typed text or the input method's event, either way
///   round: a frame's widgets take the wheel and the keys in their own order, not the order
///   they came (a list would take Home, then a wheel turn that came before it).
///
/// Everything else (one key and its own text and input method events, typed text with the same
/// modifiers, wheel movement with the same modifiers and pointer, the input method's events
/// with no key of their own, and pasted text the frame didn't ask for after typed text or the
/// input method's events with no key of their own: never after a key or the wheel) shares a
/// frame. A press of a button Fabric UI doesn't use only counts, so it shares a frame, either
/// way round, with anything but a button change, a screen reader's request or Alt tapped, and
/// but after what ends its frame (Tab, the paste shortcut, pasted text). A frame with a button
/// change or wheel movement sees the
/// pointer where it was then, in the window or on a popup's own surface (`UiInput::pointer` and
/// `popup_pointer` both), in place of where it is now. A frame of neither, waiting before one,
/// sees the pointer, while a button was held as it came, at the newest place known then: the
/// last button change or wheel turn, a frame given whole's pointer, or where the last frame
/// taken showed it, whichever was latest (so a key typed between a press and its release isn't
/// a drag to where the pointer went after the release, nor back to where the press was once a
/// drag's frames have run); with no button held, where the change after it was. A frame of
/// neither with no change after it sees the pointer where it is now. A frame with a button
/// change also has the time it happened, when that's known (`button_timed`; `frame` gives
/// each its frame's), so a click that waited is counted a double click or not by when it was
/// made (`UiInput::button_time`).
///
/// **What's held.** Every event past the first frame's waits, in order, and `take` gives the
/// next frame's each time (`has_events` says another is waiting; `focus_may_change` says one
/// waiting may move focus: any key, so an adapter that can hold keys hands the next to the input
/// method of the widget focused after it). With `Context::begin_frame`, a frame's own button
/// changes, wheel movement and events wait behind what is held (button changes first, then other
/// buttons' presses, then the wheel, then the events, with the frame's modifiers and pointer),
/// and the frame asks to be drawn again until nothing is held. Frames after the paste shortcut
/// wait for its text with `waiting_for_paste`, until the adapter gives it or gives up
/// (`paste_reply`).
///
/// **What's dropped, and the bounds.** Nothing is dropped but for these, the same for every
/// adapter and for input given whole:
///
/// - a key held repeats faster than slow frames run, one key a frame, so repeats would pile up
///   and go on acting long after the key is let go (Backspace held through slow frames deleting
///   on). So a repeat (`key_repeat`, or a key `UiInput::key_repeats` names) is dropped, with its
///   own text, while a repeat of the same key with the same modifiers still waits: one waits at
///   most, and the key stops soon after it's let go. A key not marked as a repeat is never taken
///   for one (the same letter typed twice is typed twice); an adapter that holds keys back
///   before they reach the queue drops repeats there the same way;
/// - a key press, with its own text, while `MAX_HELD_KEYS` key presses wait;
/// - the oldest screen reader request while more than `MAX_ACCESS_REQUESTS` wait (a screen
///   reader, another process, can keep asking while no frame runs);
/// - any event that would start another frame while `MAX_HELD_FRAMES` frames wait (a host
///   giving more frames' events than frames run: a click of each button, or Alt tapped twice,
///   every frame), but for the release of a button down after what waits, which always waits
///   (so a drag ends). A button press dropped leaves the button up, so its release is dropped
///   too while the bound holds, or, once frames have run, waits as a frame that changes
///   nothing. Events that join the last frame waiting (its key's text, more typed text or wheel
///   movement) still do;
/// - the paste shortcut's text has its frame's place kept from when the shortcut's frame is
///   taken until the text comes or is given up (`frames_waiting` counts it), as it goes in
///   front of what waits.
///
/// So at most `MAX_HELD_FRAMES` frames wait, and two more for the buttons' releases.
///
/// An adapter's made-up events never act as the user: a button it lets go for the user (its
/// release went where the window can't see it) is let go at no place (`button` with `at` None),
/// which ends a drag and clicks nothing.
#[derive(Default, Debug)]
pub struct InputQueue {
    batches: std::collections::VecDeque<Batch>,
    /// Frames after the paste shortcut's wait for its text: the adapter's clipboard answers
    /// later (`paste_reply`).
    paste_waits: bool,
    /// A frame taken ended with the paste shortcut, and its text hasn't come.
    paste_place: Option<u64>,
    /// That frame is the one last taken (the clipboard is asked for once).
    paste_new: bool,
    pastes: u64,
    /// The key last added is the last event, so its own text and input method events go in its
    /// frame (`key_text`, `key_ime`).
    key_open: bool,
    /// The key last added was dropped (a repeat, or past a bound), and the last event: its own
    /// text is dropped too.
    key_dropped: bool,
    /// Each button (the primary, the secondary) as it is after every change waiting: a release
    /// is kept past `MAX_HELD_FRAMES` only when it's down.
    down: [bool; 2],
    /// The newest place the pointer is known at: the last button change or wheel turn added, a
    /// frame given whole's pointer, or where the last frame taken showed it while none waits.
    last_at: Option<At>,
}

impl InputQueue {
    /// A queue for an adapter that pastes the clipboard's text as soon as a frame with the
    /// paste shortcut has run (`paste`).
    pub fn new() -> InputQueue {
        InputQueue::default()
    }

    /// A queue for an adapter whose clipboard answers some time later: frames after the paste
    /// shortcut's wait until its text comes or is given up (`paste_reply`). The adapter bounds
    /// the wait, so a clipboard that never answers doesn't stop input.
    pub fn waiting_for_paste() -> InputQueue {
        InputQueue { paste_waits: true, ..Default::default() }
    }

    /// The index of the batch an event of `kind` goes in, with `modifiers` held: `own` when
    /// it's the key last added's own (see `fits`). Any event but the key's own closes the key.
    /// None when it would start another frame while `MAX_HELD_FRAMES` wait, and isn't the
    /// release of a button down: it's dropped (see `InputQueue`).
    fn batch_for(&mut self, kind: Kind, modifiers: Modifiers, own: bool) -> Option<usize> {
        self.key_dropped = false;
        let own = own && self.key_open;
        self.key_open = own;
        if !self.batches.back().is_some_and(|b| b.fits(kind, modifiers, own)) {
            let release = matches!(kind, Kind::Button { primary, down: false, .. } if self.down[usize::from(!primary)]);
            if self.frames_waiting() >= MAX_HELD_FRAMES && !release {
                self.key_open = false;
                return None;
            }
            let held_at = self.last_at.filter(|_| self.down.contains(&true));
            self.batches.push_back(Batch { held_at, ..Default::default() });
        }
        let b = self.batches.back_mut().unwrap();
        if kind.has_modifiers() {
            b.modifiers = Some(modifiers);
        }
        Some(self.batches.len() - 1)
    }

    /// Where a key dropped is (see `key`): nowhere, which `take_back` passes over.
    const DROPPED: (usize, usize) = (usize::MAX, usize::MAX);

    /// A key went down with `modifiers` held, in a frame of its own but for presses of buttons
    /// Fabric UI doesn't use (before or after it), and its own text and input method events
    /// after it (`key_text`, `key_ime`). Returns where its event is (see `take_back`). Dropped, with its own text,
    /// while `MAX_HELD_KEYS` keys or `MAX_HELD_FRAMES` frames wait (see `InputQueue`); its place
    /// is then one `take_back` passes over.
    pub fn key(&mut self, key: Key, modifiers: Modifiers) -> (usize, usize) {
        self.add_key(key, modifiers).unwrap_or(Self::DROPPED)
    }

    /// How many key presses wait (at most `MAX_HELD_KEYS`), for an adapter that holds keys
    /// back before they reach the queue, to bound them the same way.
    pub fn keys_waiting(&self) -> usize {
        self.batches.iter().filter(|b| b.has_key()).count()
    }

    /// How many frames' events wait (at most `MAX_HELD_FRAMES`, and two more for the buttons'
    /// releases), for an adapter that holds events back before they reach the queue. The paste
    /// shortcut's text counts from when its frame is taken, as it goes in front when it comes.
    pub fn frames_waiting(&self) -> usize {
        self.batches.len() + usize::from(self.paste_place.is_some())
    }

    fn add_key(&mut self, key: Key, modifiers: Modifiers) -> Option<(usize, usize)> {
        let i = if self.keys_waiting() < MAX_HELD_KEYS { self.batch_for(Kind::Key, modifiers, false) } else { None };
        let Some(i) = i else {
            self.key_open = false;
            self.key_dropped = true;
            return None;
        };
        self.key_open = true;
        let b = &mut self.batches[i];
        b.ends = key == Key::Tab;
        b.paste = is_paste_shortcut(key, modifiers);
        b.events.push(InputEvent::Key(key));
        Some((i, b.events.len() - 1))
    }

    /// A key held repeated, with `modifiers` held: as `key`, but dropped (None), with the text
    /// it types (`key_text`), while a repeat of the same key with the same modifiers still waits
    /// (see `InputQueue`).
    pub fn key_repeat(&mut self, key: Key, modifiers: Modifiers) -> Option<(usize, usize)> {
        let waits = self.batches.iter().any(|b| b.repeat && b.modifiers == Some(modifiers) && b.events.contains(&InputEvent::Key(key)));
        if waits {
            self.key_open = false;
            self.key_dropped = true;
            return None;
        }
        let at = self.add_key(key, modifiers)?;
        self.batches[at.0].repeat = true;
        Some(at)
    }

    /// Text the key just added (`key`) typed, with `modifiers` held, given before any other
    /// event: it shares the key's frame. Given later, it's text typed alone (`text`).
    pub fn key_text(&mut self, text: String, modifiers: Modifiers) {
        if self.key_dropped {
            return;
        }
        if let Some(i) = self.batch_for(Kind::Text, modifiers, true) {
            self.batches[i].events.push(InputEvent::Text(text));
        }
    }

    /// The input method's event while it had the key just added (`key`), given before any
    /// other event: it shares the key's frame. Given later, it's as `push`.
    pub fn key_ime(&mut self, ime: Ime) {
        if let Some(i) = self.batch_for(Kind::Other, Modifiers::NONE, true) {
            self.batches[i].events.push(InputEvent::Ime(ime));
        }
    }

    /// Takes back the key event at `at` (from `key`): the input method took the key.
    pub fn take_back(&mut self, at: (usize, usize)) {
        self.key_open = false;
        // (What the key told of its frame goes with it: a paste it was, a repeat it was, and an
        // end it made. 2026-12-03: the paste kept its frame, and the repeat dropped the next)
        if let Some(b) = self.batches.get_mut(at.0)
            && at.1 < b.events.len()
            && let InputEvent::Key(k) = b.events.remove(at.1)
        {
            b.paste = false;
            b.repeat = false;
            if k == Key::Tab {
                b.ends = false;
            }
        }
        // (The last frame, left with nothing or only what the input method sent while it had the
        // key: gone, those events going where they'd have gone with no key, with what came
        // before it when they fit there, and what it sends next too, as if the key had never
        // come; 2026-12-03 review: its preedit stayed in a frame of its own)
        // (A key dropped at the bounds has no place: `DROPPED`, past every frame)
        let only_events = |b: &Batch| b.buttons.is_empty() && b.other_presses == 0 && b.wheel == Vec2::ZERO && b.wheel_at.is_none() && !b.ends && !b.paste && !b.has_key();
        if self.batches.len().checked_sub(1) == Some(at.0)
            && self.batches.back().is_some_and(only_events)
            && let Some(b) = self.batches.pop_back()
        {
            let modifiers = b.modifiers.unwrap_or(Modifiers::NONE);
            for e in b.events {
                match e {
                    InputEvent::Text(t) => self.text(t, modifiers),
                    e => self.push(e),
                }
            }
        }
    }

    /// Text typed with `modifiers` held, with no key of its own (an input method's that wasn't
    /// composing, a character no `Key` names): it never shares a frame with a key, as it may be
    /// for what's focused once that key has run, or before it. A key's own text goes by
    /// `key_text`.
    pub fn text(&mut self, text: String, modifiers: Modifiers) {
        if let Some(i) = self.batch_for(Kind::Text, modifiers, false) {
            self.batches[i].events.push(InputEvent::Text(text));
        }
    }

    /// A mouse button (the primary, or the secondary) went down or up, with `modifiers` held and
    /// the pointer `at` (None outside the window). A release the adapter makes up, for a button
    /// let go where the window can't see it, is at None: it ends a drag and clicks nothing.
    /// It's timed by the frame that takes it: `button_timed` says when it happened.
    pub fn button(&mut self, primary: bool, down: bool, modifiers: Modifiers, at: Option<Vec2>) {
        self.button_at(primary, down, modifiers, At::window(at), None);
    }

    /// As `button`, when it happened at `time` seconds, on the clock of the time frames are
    /// taken with (`UiInput::time`): the frame that takes it times double clicks by it
    /// (`UiInput::button_time`), however long it waited.
    pub fn button_timed(&mut self, primary: bool, down: bool, modifiers: Modifiers, at: Option<Vec2>, time: f64) {
        self.button_at(primary, down, modifiers, At::window(at), Some(time));
    }

    /// As `button_timed` (`time` None: as `button`), with the pointer on popup `id`'s own
    /// surface at `local`, from its top left (`UiInput::popup_pointer`): only that popup's
    /// widgets see it.
    pub fn button_on_popup(&mut self, primary: bool, down: bool, modifiers: Modifiers, id: crate::context::Id, local: Vec2, time: Option<f64>) {
        self.button_at(primary, down, modifiers, At { pointer: None, popup: Some((id, local)) }, time);
    }

    fn button_at(&mut self, primary: bool, down: bool, modifiers: Modifiers, at: At, time: Option<f64>) {
        let Some(i) = self.batch_for(Kind::Button { primary, down, at }, modifiers, false) else { return };
        self.down[usize::from(!primary)] = down;
        self.last_at = Some(at);
        let b = &mut self.batches[i];
        b.buttons.push((primary, down));
        b.click_at = Some(at);
        b.time = b.time.or(time);
    }

    /// A mouse button Fabric UI doesn't use went down (the middle button, back, forward): it
    /// does nothing but count as a press, so clicks either side of it aren't a double click.
    pub fn other_press(&mut self) {
        self.other_presses(1);
    }

    fn other_presses(&mut self, n: u32) {
        if n > 0
            && let Some(i) = self.batch_for(Kind::OtherPress, Modifiers::NONE, false)
        {
            let b = &mut self.batches[i];
            b.other_presses = b.other_presses.saturating_add(n);
        }
    }

    /// The wheel moved by `delta` points, with `modifiers` held and the pointer `at` (None
    /// outside the window): the frame sees the pointer there, so what was under it scrolls.
    pub fn wheel(&mut self, delta: Vec2, modifiers: Modifiers, at: Option<Vec2>) {
        self.wheel_at(delta, modifiers, At::window(at));
    }

    /// As `wheel`, with the pointer on popup `id`'s own surface at `local`, from its top left
    /// (`UiInput::popup_pointer`): what's under it there scrolls.
    pub fn wheel_on_popup(&mut self, delta: Vec2, modifiers: Modifiers, id: crate::context::Id, local: Vec2) {
        self.wheel_at(delta, modifiers, At { pointer: None, popup: Some((id, local)) });
    }

    /// Popup `id` was drawn `by` points from where the frame before drew it (dragged by a part of
    /// itself, say): the places on its surface waiting here, each from its top left as it was,
    /// are from where it is now, so the frames that take them see the pointer where it was in the
    /// window. (Else a popup dragged by its header moves on by as much again each frame.)
    pub fn popup_moved(&mut self, id: crate::context::Id, by: Vec2) {
        let shift = |at: &mut Option<At>| {
            if let Some(At { popup: Some((on, local)), .. }) = at
                && *on == id
            {
                *local = *local - by;
            }
        };
        for b in &mut self.batches {
            shift(&mut b.click_at);
            shift(&mut b.wheel_at);
            shift(&mut b.held_at);
        }
        shift(&mut self.last_at);
    }

    fn wheel_at(&mut self, delta: Vec2, modifiers: Modifiers, at: At) {
        let Some(i) = self.batch_for(Kind::Wheel { at }, modifiers, false) else { return };
        self.last_at = Some(at);
        let b = &mut self.batches[i];
        b.wheel = sane_wheel(b.wheel + sane_wheel(delta));
        b.wheel_at = Some(at);
    }

    /// Any other event: the input method's, Alt tapped, pasted text (`paste` puts the paste
    /// shortcut's text where it goes), a screen reader's request (`access`). Keys and typed text
    /// go by `key` and `text`, with the modifiers they had: given here, they're taken as having
    /// none.
    pub fn push(&mut self, e: InputEvent) {
        let kind = match e {
            InputEvent::Key(k) => {
                self.key(k, Modifiers::NONE);
                return;
            }
            InputEvent::Text(t) => return self.text(t, Modifiers::NONE),
            InputEvent::Access(r) => return self.access(r),
            InputEvent::AltTapped | InputEvent::Dropped { .. } => Kind::Alone,
            InputEvent::Paste(_) | InputEvent::Ime(_) => Kind::Other,
        };
        let Some(i) = self.batch_for(kind, Modifiers::NONE, false) else { return };
        let b = &mut self.batches[i];
        b.ends = kind == Kind::Alone;
        b.events.push(e);
    }

    /// An event of a frame's input given whole (`Context::begin_frame`), with `modifiers` held:
    /// typed text or the input method's event right after a key is that key's own (it shares
    /// the key's frame), and anything else goes as given to `key`, `text` or `push`.
    pub(crate) fn event(&mut self, e: InputEvent, modifiers: Modifiers) {
        match e {
            InputEvent::Key(k) => {
                self.key(k, modifiers);
            }
            InputEvent::Text(t) => self.key_text(t, modifiers),
            InputEvent::Ime(i) => self.key_ime(i),
            e => self.push(e),
        }
    }

    /// A frame's input given whole (`Context::begin_frame`), behind what waits from frames
    /// before: `down` is each button (the primary, the secondary) as the frames before saw it.
    /// Its button changes, wheel movement and events wait as an adapter's would (button changes
    /// first, then other buttons' presses, then the wheel, then the events, with the frame's
    /// modifiers and pointer, on a popup's surface too), keys `key_repeats` names going as
    /// `key_repeat` and any other as `key`, and the next frame's input is taken. So a frame's rule is the same whether its
    /// input comes through an adapter or as a `UiInput` (see `InputQueue`).
    pub(crate) fn frame(&mut self, mut input: UiInput, down: [bool; 2]) -> UiInput {
        let modifiers = input.modifiers;
        let at = At { pointer: input.pointer, popup: input.popup_pointer };
        let pending = self.batches.iter().any(|b| !b.buttons.is_empty());
        for (i, primary) in [true, false].into_iter().enumerate() {
            let b = if primary { &mut input.primary } else { &mut input.secondary };
            // (A press and release both: in the order that leaves the button as it is)
            let changes: &[bool] = match (b.pressed, b.released) {
                (true, true) if b.down => &[false, true],
                (true, true) => &[true, false],
                (true, false) => &[true],
                (false, true) => &[false],
                (false, false) => &[],
            };
            // (Changes still waiting start from the button as the frames saw it)
            let before = if pending { down[i] } else { changes.first().map_or(b.down, |d| !d) };
            *b = ButtonState { down: before, ..Default::default() };
            if !pending {
                self.down[i] = before;
            }
            for &d in changes {
                self.button_at(primary, d, modifiers, at, Some(input.click_time()));
            }
        }
        self.other_presses(std::mem::take(&mut input.other_presses));
        let wheel = std::mem::take(&mut input.wheel);
        if wheel != Vec2::ZERO {
            self.wheel_at(wheel, modifiers, at);
        }
        // (Its events happened with the pointer here: a frame given whole that skipped the
        // queue never told it where the pointer went)
        self.last_at = Some(at);
        let repeats = std::mem::take(&mut input.key_repeats);
        for (j, e) in std::mem::take(&mut input.events).into_iter().enumerate() {
            match e {
                InputEvent::Key(k) if repeats.contains(&j) => _ = self.key_repeat(k, modifiers),
                e => self.event(e, modifiers),
            }
        }
        self.take(&mut input)
    }

    /// A screen reader's request, in a frame of its own (see `InputQueue`). A screen reader
    /// (another process) can keep asking while no frame runs (the window hidden), so at most
    /// `MAX_ACCESS_REQUESTS` wait: the oldest go.
    pub fn access(&mut self, r: crate::access::AccessRequest) {
        let Some(i) = self.batch_for(Kind::Alone, Modifiers::NONE, false) else { return };
        let b = &mut self.batches[i];
        b.ends = true;
        b.events.push(InputEvent::Access(r));
        let request = |b: &Batch| matches!(b.events.as_slice(), [InputEvent::Access(_)]);
        let mut waiting = self.batches.iter().filter(|b| request(b)).count();
        while waiting > MAX_ACCESS_REQUESTS
            && let Some(oldest) = self.batches.iter().position(request)
        {
            self.batches.remove(oldest);
            waiting -= 1;
        }
    }

    /// Whether a mouse button press waits for a frame: it may bring focus back to the window or
    /// widget it's in, whatever the frames before it do.
    pub fn press_waits(&self) -> bool {
        // (Any button's press: an adapter takes focus back on each, the ones the UI only counts too)
        self.batches.iter().any(|b| b.other_presses > 0 || b.buttons.iter().any(|&(_, down)| down))
    }

    /// Whether an event waiting may move focus (any key, a mouse button, a screen reader's
    /// request, Alt tapped): a key pressed now is for the widget focused once it has run, so its
    /// input method isn't known yet. Any key counts, not only Tab: Escape, Enter, the arrows and
    /// shortcuts move focus or turn a text field's input method off or on as their frame runs.
    pub fn focus_may_change(&self) -> bool {
        self.batches.iter().any(|b| b.ends || !b.buttons.is_empty() || b.has_key())
    }

    /// The frame last taken ended with the paste shortcut, and its clipboard text is wanted
    /// (`paste`, or `paste_reply`): for the widget focused now. Said after that frame only.
    pub fn wants_paste(&self) -> Option<PasteId> {
        self.paste_place.filter(|_| self.paste_new).map(PasteId)
    }

    /// Clipboard text to paste. Wanted (`wants_paste`), it's pasted next, before anything
    /// after the shortcut; otherwise (a menu's Paste) after everything waiting.
    pub fn paste(&mut self, text: String) {
        if self.paste_place.take().is_some() {
            self.key_open = false;
            self.batches.push_front(Batch { events: vec![InputEvent::Paste(text)], ..Default::default() });
        } else {
            self.push(InputEvent::Paste(text));
        }
    }

    /// The clipboard answered paste `id` (`wants_paste`), with its text to paste, or None to
    /// give it up (no text, nowhere to paste it, or it took too long). Returns false for a paste
    /// already given up, whose text is dropped: what came after it may have run.
    pub fn paste_reply(&mut self, id: PasteId, text: Option<String>) -> bool {
        if self.paste_place != Some(id.0) {
            return false;
        }
        match text {
            Some(t) => self.paste(t),
            None => self.paste_place = None,
        }
        true
    }

    /// Events are waiting for a frame (and not for the clipboard).
    pub fn has_events(&self) -> bool {
        !self.batches.is_empty() && !self.waiting()
    }

    fn waiting(&self) -> bool {
        self.paste_waits && self.paste_place.is_some()
    }

    /// The next frame's input: `held` (the pointer, buttons and modifiers held now, and the
    /// time) with the first batch waiting, and when its button changes happened when they were
    /// given a time (`button_timed`, `UiInput::button_time`). Its buttons change `held`, whose
    /// per-frame parts are cleared after.
    pub fn take(&mut self, held: &mut UiInput) -> UiInput {
        self.paste_new = false;
        // (A key dropped as the last frame's last event has no text in this one)
        self.key_open = false;
        self.key_dropped = false;
        let batch = if self.waiting() {
            None
        } else {
            self.paste_place = None;
            self.batches.pop_front()
        };
        if let Some(b) = &batch {
            for &(primary, down) in &b.buttons {
                if primary { &mut held.primary } else { &mut held.secondary }.change(down);
            }
            held.wheel += b.wheel;
        }
        let mut out = held.clone();
        out.button_time = None;
        if let Some(b) = batch {
            out.button_time = b.time.filter(|_| !b.buttons.is_empty());
            out.other_presses = b.other_presses;
            out.events = b.events;
            if let Some(m) = b.modifiers {
                out.modifiers = m;
            }
            // (With no place of its own, while a button change or wheel turn waits after it: the
            // pointer is now past that, so where it was with the button held, or else where that
            // change was, the nearest known)
            let next = self.batches.iter().find_map(|w| if w.buttons.is_empty() { w.wheel_at } else { w.click_at });
            let waiting = next.map(|n| b.held_at.unwrap_or(n));
            if let Some(at) = b.click_at.or(b.wheel_at).or(waiting) {
                out.pointer = at.pointer;
                out.popup_pointer = at.popup;
            }
            if b.repeat {
                out.key_repeats = out.events.iter().position(|e| matches!(e, InputEvent::Key(_))).into_iter().collect();
            }
            if b.paste {
                self.pastes += 1;
                self.paste_place = Some(self.pastes);
                self.paste_new = true;
            }
        }
        // (Adapters don't tell the queue where the pointer moves, so where this frame shows it
        // is the newest place known: for what waits with a button held, up to the next button
        // change or wheel turn, and for what comes after while none waits. Else a key typed at
        // the end of a drag would see the pointer back where the press was)
        let shown = At { pointer: out.pointer, popup: out.popup_pointer };
        let placed = |w: &Batch| !w.buttons.is_empty() || w.wheel_at.is_some();
        for w in self.batches.iter_mut().take_while(|w| !placed(w)) {
            if w.held_at.is_some() {
                w.held_at = Some(shown);
            }
        }
        if !self.batches.iter().any(placed) {
            self.last_at = Some(shown);
        }
        held.end_frame();
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::vec2;

    #[test]
    fn the_input_method_is_reset_when_focus_moves_between_text_fields() {
        use crate::context::Id;
        let (a, b, button) = (Some(Id::new("a")), Some(Id::new("b")), Some(Id::new("button")));
        let mut f = ImeFocus::default();
        assert_eq!(f.frame(false, None), ImeChange::Same);
        assert_eq!(f.frame(true, a), ImeChange::On);
        assert_eq!(f.frame(true, a), ImeChange::Same);
        // A click or Tab from one field to the next
        assert_eq!(f.frame(true, b), ImeChange::Moved);
        assert_eq!(f.frame(true, b), ImeChange::Same);
        // Tab from a field to a button: the frame still drew the field's caret, but focus moved
        assert_eq!(f.frame(true, button), ImeChange::Moved);
        assert_eq!(f.frame(false, button), ImeChange::Off);
        assert!(!f.is_on());
        // Back to the first field afresh
        assert_eq!(f.frame(true, a), ImeChange::On);
    }

    /// What an input adapter gives `ImeGuard`, in order.
    #[derive(Copy, Clone, Debug)]
    enum Step {
        /// Focus moved to another text target, or the input method was turned off.
        Change,
        Reset(bool),
        Preedit(&'static str),
        Commit(&'static str),
    }

    #[test]
    fn what_an_input_method_sends_late_for_a_field_left_is_dropped_until_it_is_safe() {
        use Step::*;
        // Each ordering, and what's passed on (P a preedit, C a commit)
        let cases: &[(&str, &[Step], &[&str])] = &[
            ("a synchronous input method types what it composed during the reset", &[Preedit("ni"), Change, Reset(true), Commit("你"), Preedit(""), Reset(false), Commit("a")], &["P ni", "C a"]),
            ("asynchronous IBus types it after the reset", &[Preedit("하"), Change, Reset(true), Reset(false), Commit("하"), Preedit(""), Commit("a")], &["P 하", "C a"]),
            ("the Wayland order: the preedit cleared, then the flush", &[Preedit("하"), Change, Reset(true), Reset(false), Preedit(""), Commit("하"), Commit("a")], &["P 하", "C a"]),
            ("turned off while composing", &[Preedit("하"), Change, Reset(true), Reset(false), Commit("하")], &["P 하"]),
            ("an input method that drops it on the reset, then composing anew", &[Preedit("하"), Change, Reset(true), Preedit(""), Reset(false), Preedit("ㄱ"), Commit("가")], &["P 하", "P ㄱ", "C 가"]),
            ("an on-screen keyboard types into the new field with no keys", &[Preedit("하"), Change, Reset(true), Preedit(""), Reset(false), Commit("x")], &["P 하", "C x"]),
            ("Wayland: disabled and enabled, no reset, the input method commits on deactivation", &[Preedit("하"), Change, Preedit(""), Commit("하"), Preedit("ㅁ")], &["P 하", "P ㅁ"]),
            ("keys held behind a Tab reach the input method after the reset, before its answer", &[Preedit("하"), Change, Reset(true), Reset(false), Commit("하"), Commit("a")], &["P 하", "C a"]),
            ("the same text typed again after the flush is the new field's", &[Preedit("하"), Change, Commit("하"), Commit("하")], &["P 하", "C 하"]),
            ("focus moved on twice before the flush", &[Preedit("하"), Change, Reset(true), Reset(false), Change, Reset(true), Reset(false), Commit("하"), Commit("b")], &["P 하", "C b"]),
            ("composing anew in the next field, then moving on from it", &[Preedit("하"), Change, Commit("하"), Preedit("가"), Change, Commit("가"), Commit("c")], &["P 하", "P 가", "C c"]),
            ("nothing composed at the change holds nothing back", &[Commit("가"), Change, Reset(true), Reset(false), Commit("가")], &["C 가", "C 가"]),
        ];
        for (name, steps, want) in cases {
            let mut g = ImeGuard::default();
            let mut passed = Vec::new();
            for step in *steps {
                match *step {
                    Change => _ = g.target_changed(),
                    Reset(on) => g.resetting(on),
                    Preedit(t) => {
                        if g.preedit(t) && !t.is_empty() {
                            passed.push(format!("P {t}"));
                        }
                    }
                    Commit(t) => {
                        if g.commit(t) {
                            passed.push(format!("C {t}"));
                        }
                    }
                }
            }
            assert_eq!(passed, *want, "{name}");
            assert!(!g.composing() || matches!(steps.last(), Some(Preedit(_))), "{name}");
        }
    }

    #[test]
    fn a_frames_end_clears_what_happened_and_keeps_what_is_held() {
        let mut i = UiInput {
            pointer: Some(vec2(4.0, 5.0)),
            primary: ButtonState { down: true, pressed: true, released: false },
            secondary: ButtonState { down: false, pressed: false, released: true },
            wheel: vec2(0.0, 40.0),
            modifiers: Modifiers { shift: true, ..Default::default() },
            events: vec![InputEvent::Key(Key::Enter), InputEvent::Text("a".into())],
            time: 1.0,
            button_time: Some(0.5),
            popup_pointer: None,
            key_repeats: vec![0],
            other_presses: 2,
        };
        i.end_frame();
        assert_eq!(i.primary, ButtonState { down: true, pressed: false, released: false });
        assert_eq!(i.secondary, ButtonState::default());
        assert_eq!((i.wheel, i.events.len(), i.key_repeats.len(), i.button_time, i.other_presses), (Vec2::ZERO, 0, 0, None, 0));
        assert_eq!((i.pointer, i.modifiers.shift), (Some(vec2(4.0, 5.0)), true));
    }

    /// A middle click counts as a press (for double clicks) in order: never in a frame with a
    /// button change, so it's counted after a click before it and before a press after it.
    #[test]
    fn other_buttons_presses_wait_in_order_between_button_changes() {
        let mut q = InputQueue::new();
        let at = Some(vec2(1.0, 1.0));
        q.button(true, true, Modifiers::NONE, at);
        q.button(true, false, Modifiers::NONE, at);
        q.other_press();
        q.other_press();
        q.button(true, true, Modifiers::NONE, at);
        q.other_press();
        let mut held = UiInput::default();
        let mut frames = Vec::new();
        while q.has_events() {
            let f = q.take(&mut held);
            frames.push((f.primary.pressed, f.primary.released, f.other_presses));
        }
        assert_eq!(frames, [(true, true, 0), (false, false, 2), (true, false, 0), (false, false, 1)]);
        // Given whole: after the frame's button changes
        let f = q.frame(UiInput { primary: ButtonState { down: true, pressed: true, released: false }, other_presses: 3, ..Default::default() }, [false; 2]);
        assert_eq!((f.primary.pressed, f.other_presses), (true, 0));
        let f = q.take(&mut held);
        assert_eq!((f.primary.pressed, f.other_presses, q.has_events()), (false, 3, false));
    }

    #[test]
    fn a_button_changing_says_it_went_down_or_up() {
        let mut b = ButtonState::default();
        b.change(true);
        assert_eq!(b, ButtonState { down: true, pressed: true, released: false });
        b.change(true);
        b.change(false);
        assert_eq!(b, ButtonState { down: false, pressed: true, released: true }, "a click within one frame");
        let mut up = ButtonState::default();
        up.change(false);
        assert_eq!(up, ButtonState::default(), "up already");
    }

    #[test]
    fn keys_come_from_the_characters_they_type() {
        assert_eq!(Key::from_char('s'), Some(Key::S));
        assert_eq!(Key::from_char('S'), Some(Key::S));
        assert_eq!(Key::from_char('7'), Some(Key::Num7));
        assert_eq!(Key::from_char('['), Some(Key::BracketLeft));
        assert_eq!(Key::from_char('\\'), Some(Key::Backslash));
        assert_eq!(Key::from_char('é'), None);
        assert_eq!(Key::function(1), Some(Key::F1));
        assert_eq!(Key::function(24), Some(Key::F24));
        assert_eq!((Key::function(0), Key::function(25)), (None, None));
    }

    #[test]
    fn alt_is_tapped_only_when_pressed_and_let_go_alone() {
        let mut t = AltTap::default();
        t.alt_pressed(false);
        t.alt_pressed(false);
        assert!(t.alt_released(), "down (and repeating) and up alone");
        assert!(!t.alt_released(), "once");
        t.alt_pressed(false);
        t.other_pressed();
        assert!(!t.alt_released(), "Alt+F is a shortcut, not a tap");
        t.alt_pressed(false);
        t.other_pressed();
        t.alt_pressed(false);
        assert!(!t.alt_released(), "Alt then Ctrl (AltGr on Windows) isn't a tap, and a repeat after it doesn't make one");
        t.alt_pressed(true);
        assert!(!t.alt_released(), "Shift then Alt isn't one either");
    }

    #[test]
    fn screen_reader_requests_waiting_are_capped_to_the_newest() {
        use crate::access::{AccessAction, AccessRequest};
        let req = |n: usize| AccessRequest { target: crate::context::Id::new(n), action: AccessAction::Click };
        let mut q = InputQueue::new();
        q.key(Key::A, Modifiers::NONE);
        // Requests while no frame runs (the window hidden), across a Tab's frame end
        for n in 0..10 {
            q.access(req(n));
        }
        q.key(Key::Tab, Modifiers::NONE);
        for n in 10..1000 {
            q.access(req(n));
        }
        let events: Vec<InputEvent> = frames(&mut q).into_iter().flat_map(|(e, _)| e).collect();
        let asked: Vec<InputEvent> = events.iter().filter(|e| matches!(e, InputEvent::Access(_))).cloned().collect();
        assert_eq!(asked, (1000 - MAX_ACCESS_REQUESTS..1000).map(|n| InputEvent::Access(req(n))).collect::<Vec<_>>(), "the newest, in order");
        assert_eq!(events.iter().filter(|e| matches!(e, InputEvent::Key(_))).count(), 2, "keys are kept");
    }

    #[test]
    fn alt_held_across_a_focus_change_is_no_tap() {
        let mut t = AltTap::default();
        // Alt+Tab to another window: the release goes there
        t.alt_pressed(false);
        t.focus_changed();
        assert!(!t.alt_released());
        // Back with Alt+Tab: Alt's press was another window's, and its release here is no tap
        t.focus_changed();
        assert!(!t.alt_released());
        t.alt_pressed(false);
        assert!(t.alt_released(), "a tap after that is one");
    }

    /// The events of the frames waiting, in order.
    fn frames(q: &mut InputQueue) -> Vec<(Vec<InputEvent>, ButtonState)> {
        let mut held = UiInput::default();
        let mut out = Vec::new();
        while q.has_events() {
            let i = q.take(&mut held);
            out.push((i.events, i.primary));
        }
        out
    }

    const PRESSED: ButtonState = ButtonState { down: true, pressed: true, released: false };
    const CLICKED: ButtonState = ButtonState { down: false, pressed: true, released: true };

    #[test]
    fn keys_before_a_press_and_after_it_have_frames_of_their_own() {
        let mut q = InputQueue::new();
        let none = Modifiers::NONE;
        // "a", a click that may focus another field, then "b", all before the next frame
        q.key(Key::A, none);
        q.key_text("a".into(), none);
        q.button(true, true, none, None);
        q.button(true, false, none, None);
        q.key(Key::B, none);
        q.key_ime(Ime::Commit("b".into()));
        let up = ButtonState::default();
        assert_eq!(frames(&mut q), vec![
            (vec![InputEvent::Key(Key::A), InputEvent::Text("a".into())], up),
            (vec![], CLICKED),
            (vec![InputEvent::Key(Key::B), InputEvent::Ime(Ime::Commit("b".into()))], up),
        ]);
        assert!(!q.focus_may_change());
        // A press, a key while it's held, and its release: three frames, in order
        q.button(true, true, none, None);
        assert!(q.focus_may_change(), "a press may move focus");
        q.key(Key::Escape, none);
        q.button(true, false, none, None);
        let released = ButtonState { down: false, pressed: false, released: true };
        assert_eq!(frames(&mut q), vec![(vec![], PRESSED), (vec![InputEvent::Key(Key::Escape)], ButtonState { pressed: false, ..PRESSED }), (vec![], released)]);
    }

    #[test]
    fn a_double_click_before_a_frame_is_two_clicks() {
        let mut q = InputQueue::new();
        let at = Some(vec2(5.0, 5.0));
        for _ in 0..2 {
            q.button(true, true, Modifiers::NONE, at);
            q.button(true, false, Modifiers::NONE, at);
        }
        assert_eq!(frames(&mut q), vec![(vec![], CLICKED), (vec![], CLICKED)]);
        // The secondary pressed while the primary's click waits: a frame each too
        q.button(true, true, Modifiers::NONE, at);
        q.button(false, true, Modifiers::NONE, at);
        let mut held = UiInput::default();
        assert!(q.take(&mut held).primary.pressed && !held.secondary.down);
        assert!(q.take(&mut held).secondary.pressed);
    }

    #[test]
    fn a_paste_comes_where_its_shortcut_was_pressed() {
        let none = Modifiers::NONE;
        let mut q = InputQueue::waiting_for_paste();
        // Ctrl+V, then "x" and "y" typed before the clipboard answers
        q.key(Key::V, Modifiers::COMMAND);
        q.key(Key::X, none);
        q.key_text("x".into(), none);
        q.key(Key::Y, none);
        q.key_text("y".into(), none);
        let mut held = UiInput::default();
        assert_eq!(q.take(&mut held).events, vec![InputEvent::Key(Key::V)]);
        let id = q.wants_paste().expect("the clipboard is wanted");
        assert!(!q.has_events(), "what came after waits for its text");
        assert!(q.take(&mut held).events.is_empty());
        assert_eq!(q.wants_paste(), None, "asked for once");
        assert!(q.paste_reply(id, Some("pasted".into())));
        let up = ButtonState::default();
        assert_eq!(frames(&mut q), vec![
            (vec![InputEvent::Paste("pasted".into())], up),
            (vec![InputEvent::Key(Key::X), InputEvent::Text("x".into())], up),
            (vec![InputEvent::Key(Key::Y), InputEvent::Text("y".into())], up),
        ], "pasted, then x, then y: a frame each");
        // Given up (it took too long): what waited goes on, and the late text is dropped
        q.key(Key::V, Modifiers::COMMAND);
        q.key(Key::Y, none);
        q.take(&mut held);
        let late = q.wants_paste().expect("the clipboard is wanted again");
        assert!(q.paste_reply(late, None));
        assert_eq!(frames(&mut q), vec![(vec![InputEvent::Key(Key::Y)], ButtonState::default())]);
        assert!(!q.paste_reply(late, Some("late".into())));
        assert!(!q.has_events());
        // Without waiting, text given after the shortcut's frame still goes before what followed
        let mut q = InputQueue::new();
        q.key(Key::V, Modifiers::COMMAND);
        q.key(Key::Z, none);
        q.take(&mut held);
        assert!(q.has_events(), "nothing waits");
        q.paste("p".into());
        assert_eq!(frames(&mut q).into_iter().flat_map(|f| f.0).collect::<Vec<_>>(), vec![InputEvent::Paste("p".into()), InputEvent::Key(Key::Z)]);
    }

    #[test]
    fn a_frame_has_the_modifiers_its_keys_were_pressed_with() {
        let mut q = InputQueue::new();
        q.key(Key::A, Modifiers::NONE);
        q.key(Key::C, Modifiers::COMMAND);
        q.wheel(vec2(0.0, 40.0), Modifiers::COMMAND, None);
        let mut held = UiInput::default();
        assert_eq!(q.take(&mut held).modifiers, Modifiers::NONE);
        let ctrl = q.take(&mut held);
        assert_eq!((ctrl.events, ctrl.modifiers), (vec![InputEvent::Key(Key::C)], Modifiers::COMMAND));
        let wheel = q.take(&mut held);
        assert_eq!((wheel.modifiers, wheel.wheel), (Modifiers::COMMAND, vec2(0.0, 40.0)), "the wheel after a key in a frame of its own");
    }

    #[test]
    fn shortcuts_match_their_modifiers_exactly() {
        let held = Modifiers { command: true, ctrl: true, ..Default::default() };
        assert!(held.matches(Modifiers::COMMAND), "Ctrl is the command key");
        assert!(!held.matches(Modifiers::COMMAND_SHIFT));
        assert!(!Modifiers::COMMAND_SHIFT.matches(Modifiers::COMMAND), "Shift must not be held");
        assert!(!Modifiers::COMMAND.matches(Modifiers { ctrl: true, ..Modifiers::COMMAND }), "asked for Ctrl itself");
    }

    /// Wheel movement that isn't a number is none, and any is at most `MAX_WHEEL` each way, so
    /// one bad turn never leaves the frames after it with a wheel that isn't a number.
    #[test]
    fn a_wheel_that_isnt_a_number_moves_nothing() {
        let mut q = InputQueue::new();
        q.wheel(vec2(0.0, f32::INFINITY), Modifiers::NONE, None);
        q.wheel(vec2(f32::NAN, 40.0), Modifiers::NONE, None);
        let mut held = UiInput::default();
        assert_eq!(q.take(&mut held).wheel, vec2(0.0, 40.0));
        q.wheel(vec2(f32::MAX, -f32::MAX), Modifiers::NONE, None);
        q.wheel(vec2(f32::MAX, -f32::MAX), Modifiers::NONE, None);
        assert_eq!(q.take(&mut held).wheel, vec2(MAX_WHEEL, -MAX_WHEEL), "summed, still at most the most");
        q.wheel(vec2(0.0, 40.0), Modifiers::NONE, None);
        assert_eq!(q.take(&mut held).wheel, vec2(0.0, 40.0), "and the next frame's is its own");
        q.wheel(vec2(0.0, 40.0), Modifiers::NONE, None);
        q.wheel(vec2(0.0, f32::INFINITY), Modifiers::NONE, None);
        assert_eq!(q.take(&mut held).wheel, vec2(0.0, 40.0), "a bad turn after a good one leaves the good one");
    }

    /// A frame begun with a wheel that isn't a number has none (input not from the queue: an
    /// app's own, or the harness's).
    #[test]
    fn a_frame_begun_with_a_wheel_that_isnt_a_number_has_none() {
        let mut ctx = crate::context::Context::new();
        ctx.begin_frame(UiInput { wheel: vec2(f32::NAN, f32::NEG_INFINITY), ..Default::default() });
        assert_eq!(ctx.input.wheel, Vec2::ZERO);
        ctx.end_frame();
    }

    /// Which event may share a frame with the one before it: every kind an adapter gives, after
    /// every other. A kind added to `InputEvent` or `InputQueue` belongs here too.
    #[test]
    fn what_may_share_a_frame_with_what() {
        use crate::access::{AccessAction, AccessRequest};
        let (none, shift, ctrl) = (Modifiers::NONE, Modifiers { shift: true, ..Default::default() }, Modifiers::COMMAND);
        let at = Some(vec2(5.0, 5.0));
        let req = |action| AccessRequest { target: crate::context::Id::new("b"), action };
        type Add = Box<dyn Fn(&mut InputQueue)>;
        let kinds: Vec<(&str, Add)> = vec![
            ("key", Box::new(move |q| { q.key(Key::A, none); })),
            ("Shift+key", Box::new(move |q| { q.key(Key::A, shift); })),
            ("text", Box::new(move |q| q.text("a".into(), none))),
            ("text with Shift", Box::new(move |q| q.text("A".into(), shift))),
            ("Tab", Box::new(move |q| { q.key(Key::Tab, none); })),
            ("the paste shortcut", Box::new(move |q| { q.key(Key::V, ctrl); })),
            ("wheel", Box::new(move |q| q.wheel(vec2(0.0, 40.0), none, at))),
            ("Ctrl+wheel", Box::new(move |q| q.wheel(vec2(0.0, 40.0), ctrl, at))),
            ("wheel elsewhere", Box::new(move |q| q.wheel(vec2(0.0, 40.0), none, Some(vec2(50.0, 50.0))))),
            ("press", Box::new(move |q| q.button(true, true, none, at))),
            ("release", Box::new(move |q| q.button(true, false, none, at))),
            ("made-up release", Box::new(move |q| q.button(true, false, none, None))),
            ("input method", Box::new(|q| q.push(InputEvent::Ime(Ime::Commit("你".into()))))),
            ("screen reader focus", Box::new(move |q| q.access(req(AccessAction::Focus)))),
            ("screen reader blur", Box::new(move |q| q.access(req(AccessAction::Blur)))),
            ("screen reader click", Box::new(move |q| q.access(req(AccessAction::Click)))),
            ("Alt tapped", Box::new(|q| q.push(InputEvent::AltTapped))),
            ("pasted text", Box::new(|q| q.paste("p".into()))),
            ("key pushed", Box::new(|q| q.push(InputEvent::Key(Key::B)))),
            ("text pushed", Box::new(|q| q.push(InputEvent::Text("b".into())))),
            ("the key's text", Box::new(move |q| q.key_text("a".into(), none))),
            ("the key's input method", Box::new(|q| q.key_ime(Ime::Commit("你".into())))),
            ("other press", Box::new(|q| q.other_press())),
        ];
        // Row: the first event; column: the next one, in the order above. x: one frame
        let table = [
            "....................xxx", // key: one a frame, with its own text and input method events
            ".....................xx", // Shift+key: its input method events have no modifiers
            "..x.........x....x.xxxx", // text: with no key of its own, never with one, either way round
            "...x........x....x...xx", // text with Shift
            ".......................", // Tab ends its frame
            ".......................", // the paste shortcut too
            "......x...............x", // wheel: never with keys, text or the input method's events
            ".......x..............x", // Ctrl+wheel
            "........x.............x", // wheel elsewhere: the frame has the pointer where it turned
            "..........x............", // press: its release at the same place is a click
            ".......................", // release
            ".......................", // made-up release
            "..xx........x....x.xxxx", // input method: no modifiers of its own
            ".......................", // screen reader focus: a frame of its own
            ".......................", // screen reader blur
            ".......................", // screen reader click
            ".......................", // Alt tapped
            ".......................", // pasted text: what follows waits, whenever the clipboard answered
            "....................xxx", // key pushed: with no modifiers
            "..x.........x....x.xxxx", // text pushed
            "..x.........x....x.xxxx", // the key's text with no key before it: text typed alone
            "..xx........x....x.xxxx", // the key's input method with no key before it: as pushed
            "xxxxxxxxx...x....xxxxxx", // other press: only counted, but never with a button change
        ];
        assert_eq!(table.len(), kinds.len());
        for ((first, add_first), row) in kinds.iter().zip(table) {
            assert_eq!(row.len(), kinds.len(), "{first}");
            for ((next, add_next), want) in kinds.iter().zip(row.chars()) {
                let mut q = InputQueue::new();
                add_first(&mut q);
                add_next(&mut q);
                let frames = frames(&mut q).len();
                assert_eq!(frames == 1, want == 'x', "{first}, then {next}: {frames} frames");
            }
        }
    }

    #[test]
    fn what_may_move_focus_is_said() {
        use crate::access::{AccessAction, AccessRequest};
        let mut q = InputQueue::new();
        q.text("a".into(), Modifiers::NONE);
        q.push(InputEvent::Ime(Ime::Commit("你".into())));
        assert!(!q.focus_may_change(), "text with no key of its own");
        // Any key may: Escape closes a menu, Enter confirms a dialog, an arrow moves through a
        // list, each giving focus to a widget whose input method may differ
        for key in [Key::Escape, Key::Enter, Key::Down, Key::A] {
            q.key(key, Modifiers::NONE);
            assert!(q.focus_may_change(), "{key:?} waiting");
            frames(&mut q);
            assert!(!q.focus_may_change(), "{key:?} has run");
        }
        // A key the input method took (`take_back`) is gone, and moves nothing
        let at = q.key(Key::G, Modifiers::NONE);
        q.take_back(at);
        q.key_ime(Ime::Preedit { text: "ㅎ".into(), cursor: Some((1, 1)) });
        assert!(!q.focus_may_change(), "taken by the input method");
        frames(&mut q);
        q.access(AccessRequest { target: crate::context::Id::new("b"), action: AccessAction::Focus });
        assert!(q.focus_may_change(), "a screen reader's request");
        frames(&mut q);
        q.push(InputEvent::AltTapped);
        assert!(q.focus_may_change(), "Alt tapped, to the menu bar");
    }

    /// Text typed into A, then (before the next frame) a screen reader moves focus to B, which
    /// happens as a frame begins: the text is still A's.
    #[test]
    fn text_typed_before_a_screen_readers_focus_request_is_for_the_field_it_was_typed_in() {
        use crate::access::{AccessAction, AccessRequest};
        use crate::harness::Harness;
        use crate::access::Role;
        let two = |ui: &mut crate::Ui, s: &mut (String, String)| {
            ui.text_edit(&mut s.0, "A");
            ui.text_edit(&mut s.1, "B");
        };
        for action in [AccessAction::Focus, AccessAction::Blur] {
            let mut h = Harness::new_state(two, (String::new(), String::new()));
            h.click(Role::TextInput, "A");
            let target = if action == AccessAction::Focus { h.get(Role::TextInput, "B").id } else { h.get(Role::TextInput, "A").id };
            let mut q = InputQueue::new();
            q.key(Key::X, Modifiers::NONE);
            q.text("x".into(), Modifiers::NONE);
            q.push(InputEvent::Ime(Ime::Commit("你".into())));
            q.access(AccessRequest { target, action: action.clone() });
            q.text("y".into(), Modifiers::NONE);
            let mut held = UiInput::default();
            while q.has_events() {
                let f = q.take(&mut held);
                h.events(f.events, f.modifiers);
            }
            let after = if action == AccessAction::Focus { "y" } else { "" };
            assert_eq!(h.state(), &("x你".to_string(), after.to_string()), "{action:?}");
        }
    }

    /// The input method composing, then taking a key (`take_back`), then committing: one frame,
    /// as if the key had never come (not two, the key's left empty between them).
    #[test]
    fn a_key_the_input_method_takes_leaves_no_frame_between_its_events() {
        let mut q = InputQueue::new();
        q.push(InputEvent::Ime(Ime::Preedit { text: "n".into(), cursor: Some((1, 1)) }));
        let at = q.key(Key::Space, Modifiers::NONE);
        q.take_back(at);
        q.push(InputEvent::Ime(Ime::Commit("你".into())));
        let got = frames(&mut q);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].0, vec![InputEvent::Ime(Ime::Preedit { text: "n".into(), cursor: Some((1, 1)) }), InputEvent::Ime(Ime::Commit("你".into()))]);
        // The same when it sends them while it has the key (`key_ime`: GTK's simple input
        // method answers before saying it took the key), and the key's own text too
        let mut q = InputQueue::new();
        q.push(InputEvent::Ime(Ime::Enabled));
        let at = q.key(Key::N, Modifiers::NONE);
        q.key_ime(Ime::Preedit { text: "n".into(), cursor: Some((1, 1)) });
        q.take_back(at);
        let at = q.key(Key::I, Modifiers::NONE);
        q.key_ime(Ime::Preedit { text: "ni".into(), cursor: Some((2, 2)) });
        q.key_text("i".into(), Modifiers::NONE);
        q.take_back(at);
        q.text("x".into(), Modifiers::NONE);
        let got = frames(&mut q);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].0, vec![
            InputEvent::Ime(Ime::Enabled),
            InputEvent::Ime(Ime::Preedit { text: "n".into(), cursor: Some((1, 1)) }),
            InputEvent::Ime(Ime::Preedit { text: "ni".into(), cursor: Some((2, 2)) }),
            InputEvent::Text("i".into()),
            InputEvent::Text("x".into()),
        ]);
        // A key that shares its frame with more than the input method's events keeps it
        let mut q = InputQueue::new();
        q.other_press();
        let at = q.key(Key::N, Modifiers::NONE);
        q.key_ime(Ime::Preedit { text: "n".into(), cursor: Some((1, 1)) });
        q.take_back(at);
        assert_eq!(frames(&mut q).len(), 1);
    }

    /// Text and the input method's events with no key of their own, then a key that moves focus
    /// as its frame runs (Escape on a menu bar title, Enter on a menu item), given as one frame:
    /// the text is for the widget focused before the key, as with a frame between them, not the
    /// field the key gives focus to (a menu passes on what it doesn't use).
    #[test]
    fn text_with_no_key_of_its_own_before_a_key_is_for_what_was_focused_then() {
        use crate::harness::Harness;
        use crate::access::Role;
        type S = (String, Vec<&'static str>);
        let app = |ui: &mut crate::Ui, s: &mut S| {
            ui.menu_bar(|ui| {
                ui.menu("File", |ui| {
                    if ui.menu_item("New").clicked() {
                        s.1.push("New");
                    }
                });
            });
            ui.text_edit(&mut s.0, "Name");
        };
        let ime = |t: &str| InputEvent::Ime(Ime::Commit(t.into()));
        let cases: [(bool, InputEvent, Key, &[&str]); 3] = [
            (false, InputEvent::Text("ß".into()), Key::Escape, &[]),
            (true, InputEvent::Text("zz".into()), Key::Enter, &["New"]),
            (true, ime("q"), Key::Enter, &["New"]),
        ];
        for (open, typed, key, chosen) in cases {
            for one_frame in [false, true] {
                let mut h = Harness::new_state(app, ("hello".to_string(), Vec::new()));
                h.click(Role::TextInput, "Name");
                if open {
                    h.click(Role::MenuItem, "File");
                    h.press(Key::Down);
                } else {
                    h.press(Key::F10);
                }
                if one_frame {
                    h.events(vec![typed.clone(), InputEvent::Key(key)], Modifiers::NONE);
                } else {
                    h.events(vec![typed.clone()], Modifiers::NONE);
                    h.press(key);
                }
                h.steps(2);
                assert_eq!(h.state(), &("hello".to_string(), chosen.to_vec()), "{typed:?} then {key:?}, one frame: {one_frame}");
            }
        }
    }

    /// Alt tapped moves focus to the menu bar, or back from it as the bar runs: what's typed
    /// before or after it in the same wait goes where it would with a frame between.
    #[test]
    fn alt_tapped_has_a_frame_of_its_own() {
        use crate::harness::Harness;
        use crate::access::Role;
        let app = |ui: &mut crate::Ui, s: &mut String| {
            ui.menu_bar(|ui| {
                ui.menu("File", |ui| {
                    ui.menu_item("New");
                });
            });
            ui.text_edit(s, "Body");
        };
        // Typing, Alt tapped, typing, Alt tapped, typing: before the next frame, or a frame each
        let run = |frame_each: bool| {
            let mut h = Harness::new_state(app, String::new());
            h.click(Role::TextInput, "Body");
            let mut q = InputQueue::new();
            let mut held = UiInput::default();
            let mut play = |q: &mut InputQueue, h: &mut Harness<String>| {
                while q.has_events() {
                    let f = q.take(&mut held);
                    h.events(f.events, f.modifiers);
                }
            };
            for (n, c) in ["a", "b", "c"].into_iter().enumerate() {
                if n > 0 {
                    q.push(InputEvent::AltTapped);
                }
                q.text(c.into(), Modifiers::NONE);
                if frame_each {
                    play(&mut q, &mut h);
                }
            }
            play(&mut q, &mut h);
            (h.focused().map(|n| n.label), h.state().clone())
        };
        assert!(!run(true).1.contains('b'), "b went to the menu bar");
        assert_eq!(run(false), run(true));
    }

    /// A character typed alone (one no key has: an input method's, é on a key `Key` doesn't
    /// name), then Alt+F before the next frame: the Alt is F's only, so File opens.
    #[test]
    fn text_typed_alone_then_a_shortcut_has_frames_of_their_own() {
        use crate::harness::Harness;
        use crate::access::Role;
        let app = |ui: &mut crate::Ui, s: &mut String| {
            ui.menu_bar(|ui| {
                ui.menu("File", |ui| {
                    ui.menu_item("New");
                });
            });
            ui.text_edit(s, "Body");
        };
        let mut h = Harness::new_state(app, String::new());
        h.click(Role::TextInput, "Body");
        let mut q = InputQueue::new();
        q.text("ы".into(), Modifiers::NONE);
        q.key(Key::F, Modifiers { alt: true, ..Default::default() });
        let mut held = UiInput::default();
        while q.has_events() {
            let f = q.take(&mut held);
            h.events(f.events, f.modifiers);
        }
        assert!(h.query(Role::Menu, "File").is_some(), "File opened");
        assert_eq!(h.state(), "ы");
    }

    /// A release an adapter makes up (at no place) as a button's real release goes elsewhere
    /// ends the press without clicking what's under the pointer.
    #[test]
    fn a_made_up_release_clicks_nothing() {
        use crate::access::Role;
        let mut ctx = crate::context::Context::new();
        let rect = crate::geom::Rect::from_min_size(Vec2::ZERO, vec2(400.0, 300.0));
        let mut clicks = 0;
        let mut frame = |ctx: &mut crate::context::Context, input: UiInput| {
            ctx.run(input, rect, |ui| {
                if ui.button("Delete").clicked() {
                    clicks += 1;
                }
            })
        };
        let p = frame(&mut ctx, UiInput::default()).access.find(Role::Button, "Delete").unwrap().rect.center();
        let mut q = InputQueue::new();
        let mut held = UiInput { pointer: Some(p), ..Default::default() };
        q.button(true, true, Modifiers::NONE, Some(p));
        q.button(true, false, Modifiers::NONE, None);
        let mut pointers = Vec::new();
        while q.has_events() {
            let i = q.take(&mut held);
            pointers.push(i.pointer);
            frame(&mut ctx, i);
        }
        frame(&mut ctx, held.clone());
        assert_eq!(pointers, vec![Some(p), None], "the release is at no place");
        assert_eq!(clicks, 0);
        assert!(!held.primary.down, "let go");
    }

    /// Plays `keys` (each with the text it types, if any) into a harness: through the queue
    /// before a frame, or a frame each.
    fn play_keys<S>(h: &mut crate::harness::Harness<S>, keys: &[(Key, Option<&str>)], queued: bool) {
        let none = Modifiers::NONE;
        if queued {
            let mut q = InputQueue::new();
            for (k, t) in keys {
                q.key(*k, none);
                if let Some(t) = t {
                    q.key_text(t.to_string(), none);
                }
            }
            let mut held = UiInput::default();
            while q.has_events() {
                let f = q.take(&mut held);
                h.events(f.events, f.modifiers);
            }
        } else {
            for (k, t) in keys {
                let mut e = vec![InputEvent::Key(*k)];
                if let Some(t) = t {
                    e.push(InputEvent::Text(t.to_string()));
                }
                h.events(e, none);
            }
        }
    }

    /// Keys pressed faster than frames (fast typing, a key repeating through a slow frame, keys
    /// held through a paste's wait) each act as with a frame between them: most widgets take one
    /// press of a key a frame, and menus, popups and lists move focus on Escape, Enter and the
    /// arrows.
    #[test]
    fn keys_waiting_for_a_frame_act_as_with_a_frame_each() {
        use crate::access::Role;
        use crate::harness::Harness;
        #[derive(Clone, Debug, Default, PartialEq)]
        struct S {
            body: String,
            chosen: Vec<&'static str>,
        }
        let app = |ui: &mut crate::Ui, s: &mut S| {
            let r = ui.text_edit(&mut s.body, "Body");
            ui.context_menu(&r, |ui| {
                for name in ["Cut", "Copy", "Paste"] {
                    if ui.menu_item(name).clicked() {
                        s.chosen.push(name);
                    }
                }
            });
        };
        // A field's context menu opened with the menu key, then keys before the next frame
        let run = |keys: &[(Key, Option<&str>)], queued: bool| {
            let mut h = Harness::new_state(app, S::default());
            h.click(Role::TextInput, "Body");
            h.press(Key::ContextMenu);
            play_keys(&mut h, keys, queued);
            (h.state().clone(), h.focused().map(|n| n.label))
        };
        type Keys = &'static [(Key, Option<&'static str>)];
        let cases: [(&str, Keys, &str, &[&str]); 3] = [
            ("Down, Down, Enter", &[(Key::Down, None), (Key::Down, None), (Key::Enter, None)], "", &["Paste"]),
            ("Escape, then x", &[(Key::Escape, None), (Key::X, Some("x"))], "x", &[]),
            ("Enter, then y", &[(Key::Enter, None), (Key::Y, Some("y"))], "y", &["Cut"]),
        ];
        for (name, keys, body, chosen) in cases {
            let each = run(keys, false);
            assert_eq!((each.0.body.as_str(), each.0.chosen.as_slice()), (body, chosen), "{name}, a frame each");
            assert_eq!(run(keys, true), each, "{name}, queued");
        }
        // A combo box focused, Down three times
        let combo = |queued: bool| {
            let mut h = Harness::new_state(|ui, s: &mut usize| {
                ui.combo("Size", s, &["S", "M", "L", "XL"]);
            }, 0usize);
            h.press(Key::Tab);
            play_keys(&mut h, &[(Key::Down, None); 3], queued);
            *h.state()
        };
        assert_eq!(combo(false), 3);
        assert_eq!(combo(true), 3, "queued");
    }

    /// A key held repeats faster than frames: a repeat is dropped, its text too, while a repeat
    /// of the same key with the same modifiers waits, so one waits at most.
    #[test]
    fn a_key_repeating_faster_than_frames_has_one_repeat_waiting_at_most() {
        let (none, shift) = (Modifiers::NONE, Modifiers::SHIFT);
        let mut q = InputQueue::new();
        q.key(Key::X, none);
        q.key_text("x".into(), none);
        for _ in 0..10 {
            q.key_repeat(Key::X, none);
            q.key_text("x".into(), none);
        }
        // Another key's repeat, and X's with Shift, aren't X's
        q.key_repeat(Key::Backspace, none);
        q.key_repeat(Key::X, shift);
        q.key_text("X".into(), shift);
        assert_eq!(q.key_repeat(Key::X, shift), None, "dropped");
        q.key_text("X".into(), shift);
        q.text("é".into(), none);
        let x = vec![InputEvent::Key(Key::X), InputEvent::Text("x".into())];
        let up = ButtonState::default();
        assert_eq!(frames(&mut q), vec![
            (x.clone(), up),
            (x.clone(), up),
            (vec![InputEvent::Key(Key::Backspace)], up),
            (vec![InputEvent::Key(Key::X), InputEvent::Text("X".into())], up),
            (vec![InputEvent::Text("é".into())], up),
        ], "the press, one repeat, then each other one once; text after a dropped repeat that isn't its own is kept");
        // Once its frame has run, the next repeat waits again
        q.key_repeat(Key::X, none);
        q.key_repeat(Key::X, none);
        assert_eq!(frames(&mut q), vec![(vec![InputEvent::Key(Key::X)], up)]);
        // A repeat taken back by the input method doesn't wait
        let at = q.key_repeat(Key::X, none).expect("waits");
        q.take_back(at);
        assert!(q.key_repeat(Key::X, none).is_some());
    }

    /// Backspace held at the end of a 200 character field: the system repeats it every 30 ms
    /// while frames take 50 ms. Repeats piling up went on deleting long after it was let go.
    #[test]
    fn a_key_held_through_slow_frames_stops_soon_after_it_is_let_go() {
        use crate::access::Role;
        let mut h = crate::harness::Harness::new_state(|ui, s: &mut String| {
            ui.text_edit(s, "Name");
        }, "x".repeat(200));
        h.click(Role::TextInput, "Name");
        h.press(Key::End);
        let mut q = InputQueue::new();
        let mut held = UiInput::default();
        // In milliseconds: a repeat every 30, a frame every 50, let go at 1500
        let (mut key_at, mut frame_at, release) = (0, 0, 1500);
        let mut at_release = None;
        while frame_at < 5000 {
            while key_at <= frame_at && key_at < release {
                if key_at == 0 {
                    q.key(Key::Backspace, Modifiers::NONE);
                } else {
                    q.key_repeat(Key::Backspace, Modifiers::NONE);
                }
                key_at += 30;
            }
            if frame_at >= release && at_release.is_none() {
                at_release = Some(200 - h.state().chars().count());
            }
            let i = q.take(&mut held);
            h.run(i);
            frame_at += 50;
        }
        let at_release = at_release.unwrap();
        let after = 200 - h.state().chars().count() - at_release;
        assert!(at_release >= 25, "one a frame while held: {at_release}");
        assert!(after <= 2, "{after} deleted after it was let go");
    }

    /// Text with no key of its own (an asynchronous input method's, typed after it had the key)
    /// right after a key isn't that key's: it goes where it would with a frame between.
    #[test]
    fn text_typed_alone_after_a_key_waits_for_the_keys_frame() {
        use crate::access::Role;
        use crate::harness::Harness;
        let app = |ui: &mut crate::Ui, s: &mut String| {
            let r = ui.text_edit(s, "Body");
            ui.context_menu(&r, |ui| {
                ui.menu_item("Cut");
            });
        };
        let mut h = Harness::new_state(app, String::new());
        h.click(Role::TextInput, "Body");
        h.press(Key::ContextMenu);
        let mut q = InputQueue::new();
        q.key(Key::Escape, Modifiers::NONE);
        q.text("x".into(), Modifiers::NONE);
        q.push(InputEvent::Ime(Ime::Commit("你".into())));
        let mut held = UiInput::default();
        while q.has_events() {
            let f = q.take(&mut held);
            h.events(f.events, f.modifiers);
        }
        assert_eq!(h.state(), "x你", "typed into the field, once the menu closed");
    }

    /// A key typed between a press and its release, the pointer moved away after the release,
    /// before the frames run (2026-12-03): the key's frame saw the pointer where it went, with
    /// the button held, a drag across the field that never happened.
    #[test]
    fn a_frame_between_a_press_and_its_release_sees_the_pointer_where_the_button_was_held() {
        use crate::access::Role;
        use crate::harness::Harness;
        let mut h = Harness::new_state(
            |ui, s: &mut (String, String)| {
                ui.text_edit(&mut s.0, "A");
                ui.text_edit(&mut s.1, "B");
            },
            ("hello world".to_string(), "foo bar".to_string()),
        );
        let b = h.get(Role::TextInput, "B").rect.center();
        let far = vec2(b.x, b.y + 80.0);
        let mut q = InputQueue::new();
        q.button(true, true, Modifiers::NONE, Some(b));
        q.key(Key::V, Modifiers::NONE);
        q.key_text("v".into(), Modifiers::NONE);
        q.button(true, false, Modifiers::NONE, Some(b));
        let mut held = UiInput { pointer: Some(far), ..Default::default() };
        let mut pointers = Vec::new();
        while q.has_events() {
            let f = q.take(&mut held);
            pointers.push(f.pointer);
            h.run(f);
        }
        h.run(UiInput { pointer: Some(far), ..Default::default() });
        assert_eq!(pointers, vec![Some(b); 3], "every frame up to the release sees it at B");
        assert_eq!(h.state().1, "v", "typed over what the focusing click chose");
    }

    /// The same with frames given whole: a press given alone skips the queue, and the keys
    /// given with the button held, more than a frame's, waited before its release. They're
    /// seen where that frame's pointer was, not where an earlier click went through the queue.
    #[test]
    fn keys_given_whole_with_a_button_held_are_seen_where_that_frame_had_the_pointer() {
        use crate::harness::Harness;
        let mut h = Harness::new_state(
            |ui, seen: &mut Vec<Option<Vec2>>| {
                let i = ui.ctx().input();
                if i.events.iter().any(|e| matches!(e, InputEvent::Key(_))) {
                    let p = i.pointer;
                    seen.push(p);
                }
            },
            Vec::new(),
        );
        let (q, p) = (vec2(10.0, 10.0), vec2(100.0, 100.0));
        let click = ButtonState { down: false, pressed: true, released: true };
        let key = |k| vec![InputEvent::Key(k), InputEvent::Text("x".into())];
        // A click and a key at Q, through the queue
        h.run(UiInput { pointer: Some(q), primary: click, events: key(Key::X), ..Default::default() });
        h.step();
        // Pressed at P, alone; two keys with it held; let go there
        h.run(UiInput { pointer: Some(p), primary: ButtonState { down: true, pressed: true, released: false }, ..Default::default() });
        h.run(UiInput { pointer: Some(p), primary: ButtonState { down: true, ..Default::default() }, events: [key(Key::X), key(Key::X)].concat(), ..Default::default() });
        h.run(UiInput { pointer: Some(p), primary: ButtonState { down: false, pressed: false, released: true }, ..Default::default() });
        h.steps(3);
        assert_eq!(h.state(), &vec![Some(q), Some(p), Some(p)]);
    }

    /// The wheel turned over A, then the pointer moved over B, before the next frame: A
    /// scrolls, not B. And a turn somewhere else is a frame of its own.
    #[test]
    fn the_wheel_scrolls_what_was_under_the_pointer_when_it_turned() {
        use crate::harness::Harness;
        let mut h = Harness::new(|ui| {
            ui.horizontal(|ui| {
                for name in ["A", "B"] {
                    ui.scroll_area(name, 100.0, |ui| {
                        for i in 0..40 {
                            ui.label(&format!("{name} {i}"));
                        }
                    });
                }
            });
        });
        let (a, b) = (h.get_label("A 0").rect.center(), h.get_label("B 0").rect.center());
        let mut q = InputQueue::new();
        q.wheel(vec2(0.0, -120.0), Modifiers::NONE, Some(a));
        q.wheel(vec2(0.0, -40.0), Modifiers::NONE, Some(b));
        let mut held = UiInput { pointer: Some(b), ..Default::default() };
        let mut frames = Vec::new();
        while q.has_events() {
            let f = q.take(&mut held);
            frames.push((f.pointer, f.wheel));
            h.run(f);
            h.step();
        }
        assert_eq!(frames, vec![(Some(a), vec2(0.0, -120.0)), (Some(b), vec2(0.0, -40.0))]);
        assert!(h.get_label("A 0").offscreen, "A scrolled");
        assert_eq!(held.pointer, Some(b), "the pointer is where it is after");
        // Turned twice at one place: one frame
        q.wheel(vec2(0.0, 40.0), Modifiers::NONE, Some(a));
        q.wheel(vec2(0.0, 40.0), Modifiers::NONE, Some(a));
        let f = q.take(&mut held);
        assert_eq!((f.pointer, f.wheel, q.has_events()), (Some(a), vec2(0.0, 80.0), false));
    }

    /// The keys of the frames `q` gives from now on, each frame's together.
    fn frames_keys(q: &mut InputQueue, first: UiInput) -> Vec<Vec<Key>> {
        let mut out = vec![keys_of(&q.frame(first, [false; 2]))];
        while q.has_events() {
            out.push(keys_of(&q.frame(UiInput::default(), [false; 2])));
        }
        out
    }

    #[test]
    fn keys_given_whole_are_bounded_and_only_a_marked_repeat_still_waiting_is_dropped() {
        let keys = |ks: &[Key]| UiInput { events: ks.iter().map(|&k| InputEvent::Key(k)).collect(), ..Default::default() };
        let repeats = |ks: &[Key]| UiInput { key_repeats: (0..ks.len()).collect(), ..keys(ks) };
        // Many keys at once: at most MAX_HELD_KEYS wait
        let mut q = InputQueue::new();
        let many: Vec<Key> = (0..100).map(|i| if i % 2 == 0 { Key::A } else { Key::B }).collect();
        let frames = frames_keys(&mut q, keys(&many));
        assert_eq!(frames.len(), MAX_HELD_KEYS, "{frames:?}");
        // Repeats marked: one waits at most, as an adapter's `key_repeat`
        let mut q = InputQueue::new();
        assert_eq!(keys_of(&q.frame(keys(&[Key::Backspace, Key::Backspace]), [false; 2])), [Key::Backspace]);
        assert_eq!(frames_keys(&mut q, repeats(&[Key::Backspace, Key::Backspace, Key::Backspace])), [[Key::Backspace], [Key::Backspace]]);
        assert!(!q.has_events(), "the press, then one repeat; the other repeats were dropped");
        // Not marked, the same key given again while it waits from a frame before is a press
        let mut q = InputQueue::new();
        assert_eq!(keys_of(&q.frame(keys(&[Key::Backspace, Key::Backspace]), [false; 2])), [Key::Backspace]);
        assert_eq!(frames_keys(&mut q, keys(&[Key::Backspace, Key::Backspace])), [[Key::Backspace], [Key::Backspace], [Key::Backspace]]);
        let mut q = InputQueue::new();
        assert_eq!(keys_of(&q.frame(keys(&[Key::A, Key::B]), [false; 2])), [Key::A]);
        assert_eq!(frames_keys(&mut q, keys(&[Key::A, Key::B])), [[Key::B], [Key::A], [Key::B]]);
        // Shift+Backspace's repeat is another key's than Backspace's
        let mut q = InputQueue::new();
        q.frame(repeats(&[Key::Backspace, Key::Backspace]), [false; 2]);
        let shifted = UiInput { modifiers: Modifiers::SHIFT, ..repeats(&[Key::Backspace]) };
        assert_eq!(frames_keys(&mut q, shifted), [[Key::Backspace]]);
        assert!(!q.has_events());
        // A frame taken from a queue carries its repeat, so given whole it's still one
        let mut q = InputQueue::new();
        q.key(Key::X, Modifiers::NONE);
        q.key_repeat(Key::X, Modifiers::NONE);
        let mut held = UiInput::default();
        assert!(q.take(&mut held).key_repeats.is_empty(), "the press");
        assert_eq!(q.take(&mut held).key_repeats, [0], "the repeat");
    }

    /// A host with no repeat flag types "hello" over two slow frames: the second l isn't taken
    /// for a repeat of the first, still waiting from the frame before.
    #[test]
    fn a_double_letter_typed_across_a_frame_boundary_while_keys_wait_is_typed_twice() {
        use crate::context::Context;
        use crate::geom::Rect;
        let rect = Rect::from_min_size(Vec2::ZERO, vec2(300.0, 100.0));
        let typed = |s: &str| s.chars().flat_map(|c| [InputEvent::Key(Key::from_char(c).unwrap()), InputEvent::Text(c.to_string())]).collect::<Vec<_>>();
        let mut ctx = Context::new();
        let mut got = String::new();
        let mut run = |ctx: &mut Context, i: UiInput| {
            ctx.run(i, rect, |ui| {
                for e in &ui.ctx().input().events {
                    if let InputEvent::Text(t) = e {
                        got.push_str(t);
                    }
                }
            });
        };
        run(&mut ctx, UiInput { events: typed("hel"), ..Default::default() });
        run(&mut ctx, UiInput { events: typed("lo"), time: 0.1, ..Default::default() });
        let mut t = 0.2;
        while ctx.has_held_input() {
            run(&mut ctx, UiInput { time: t, ..Default::default() });
            t += 0.01;
        }
        assert_eq!(got, "hello");
    }

    /// With popups in surfaces of their own, a click and a wheel turn on a popup's surface wait
    /// behind keys: the frames they run in see the pointer on that popup, where they happened,
    /// not where the pointer is by then (in the main window).
    #[test]
    fn a_click_or_wheel_turn_on_a_popups_surface_waiting_behind_keys_runs_on_that_popup() {
        let menu = crate::context::Id::new("menu");
        let click = ButtonState { down: false, pressed: true, released: true };
        let mut q = InputQueue::new();
        let mut seen = Vec::new();
        let mut run = |q: &mut InputQueue, i: UiInput, down: [bool; 2]| {
            let f = q.frame(i, down);
            seen.push((f.primary.pressed, f.wheel, f.pointer, f.popup_pointer));
        };
        let down = [Key::Down, Key::Down, Key::Down].map(InputEvent::Key).to_vec();
        run(&mut q, UiInput { events: down, ..Default::default() }, [false; 2]);
        run(&mut q, UiInput { popup_pointer: Some((menu, vec2(10.0, 30.0))), primary: click, time: 0.1, ..Default::default() }, [false; 2]);
        run(&mut q, UiInput { popup_pointer: Some((menu, vec2(10.0, 90.0))), wheel: vec2(0.0, -40.0), time: 0.2, ..Default::default() }, [false; 2]);
        let mut t = 0.3;
        while q.has_events() {
            run(&mut q, UiInput { pointer: Some(vec2(200.0, 50.0)), time: t, ..Default::default() }, [false; 2]);
            t += 0.1;
        }
        let clicked: Vec<_> = seen.iter().filter(|s| s.0).collect();
        assert_eq!(clicked, [&(true, Vec2::ZERO, None, Some((menu, vec2(10.0, 30.0))))], "{seen:?}");
        let wheeled: Vec<_> = seen.iter().filter(|s| s.1 != Vec2::ZERO).collect();
        assert_eq!(wheeled, [&(false, vec2(0.0, -40.0), None, Some((menu, vec2(10.0, 90.0))))], "{seen:?}");
    }

    /// An adapter showing popups in surfaces of their own gives a click and a wheel turn on a
    /// popup's surface as they come, behind a key: the frames they run in see the pointer on
    /// that popup, where each was.
    #[test]
    fn an_adapter_gives_clicks_and_the_wheel_on_a_popups_surface() {
        let menu = crate::context::Id::new("menu");
        let mut q = InputQueue::new();
        q.key(Key::Down, Modifiers::NONE);
        q.button_on_popup(true, true, Modifiers::NONE, menu, vec2(10.0, 30.0), Some(0.1));
        q.button_on_popup(true, false, Modifiers::NONE, menu, vec2(10.0, 30.0), Some(0.15));
        q.wheel_on_popup(vec2(0.0, -40.0), Modifiers::NONE, menu, vec2(10.0, 90.0));
        let mut held = UiInput { pointer: Some(vec2(200.0, 50.0)), ..Default::default() };
        let mut seen = Vec::new();
        for _ in 0..4 {
            let f = q.take(&mut held);
            seen.push((f.primary.pressed, f.wheel, f.popup_pointer));
        }
        assert!(!seen[0].0, "the key's frame first");
        assert_eq!(seen[1], (true, Vec2::ZERO, Some((menu, vec2(10.0, 30.0)))), "{seen:?}");
        assert!(seen.contains(&(false, vec2(0.0, -40.0), Some((menu, vec2(10.0, 90.0))))), "{seen:?}");
    }

    /// A popup drawn elsewhere (dragged by its header) while a press on its surface waits: the
    /// frame taking it sees the pointer where it was in the window, from where the popup is now.
    #[test]
    fn a_place_waiting_on_a_popup_drawn_elsewhere_is_from_where_it_is_now() {
        let panel = crate::context::Id::new("panel");
        let other = crate::context::Id::new("other");
        let mut q = InputQueue::new();
        q.key(Key::Down, Modifiers::NONE);
        q.button_on_popup(true, true, Modifiers::NONE, panel, vec2(20.0, 10.0), None);
        q.wheel_on_popup(vec2(0.0, -40.0), Modifiers::NONE, other, vec2(5.0, 5.0));
        q.popup_moved(panel, vec2(6.0, 4.0));
        let mut held = UiInput::default();
        let seen: Vec<_> = (0..4).map(|_| q.take(&mut held).popup_pointer).collect();
        assert!(seen.contains(&Some((panel, vec2(14.0, 6.0)))), "{seen:?}");
        assert!(seen.contains(&Some((other, vec2(5.0, 5.0)))), "another popup's stays: {seen:?}");
    }

    /// A host giving more frames' events than frames run (a click of each button, or Alt
    /// tapped twice, every frame) doesn't grow the queue without bound; and a release of a
    /// button down still waits past the bound, so a drag ends.
    #[test]
    fn frames_waiting_are_bounded_but_a_buttons_release_still_waits() {
        let click = ButtonState { down: false, pressed: true, released: true };
        let mut q = InputQueue::new();
        let mut down = [false; 2];
        for t in 0..1000 {
            let f = q.frame(UiInput { primary: click, secondary: click, time: t as f64, ..Default::default() }, down);
            down = [f.primary.down, f.secondary.down];
            assert!(q.batches.len() <= MAX_HELD_FRAMES + 2, "{}", q.batches.len());
        }
        let mut q = InputQueue::new();
        for _ in 0..1000 {
            q.frame(UiInput { events: vec![InputEvent::AltTapped, InputEvent::AltTapped], ..Default::default() }, [false; 2]);
            assert!(q.batches.len() <= MAX_HELD_FRAMES, "{}", q.batches.len());
        }
        // A drag started, then the queue filled: its release still waits, and ends it
        let mut q = InputQueue::new();
        q.button(true, true, Modifiers::NONE, Some(vec2(1.0, 1.0)));
        for _ in 0..MAX_HELD_FRAMES * 2 {
            q.push(InputEvent::AltTapped);
        }
        assert_eq!(q.batches.len(), MAX_HELD_FRAMES);
        // (A press past the bound is dropped, and its release with it)
        q.button(false, true, Modifiers::NONE, Some(vec2(1.0, 1.0)));
        q.button(false, false, Modifiers::NONE, Some(vec2(1.0, 1.0)));
        q.button(true, false, Modifiers::NONE, Some(vec2(2.0, 2.0)));
        assert_eq!(q.batches.len(), MAX_HELD_FRAMES + 1);
        let mut held = UiInput::default();
        let (mut released, mut secondary) = (false, false);
        while q.has_events() {
            let f = q.take(&mut held);
            released |= f.primary.released;
            secondary |= f.secondary.pressed || f.secondary.released;
        }
        assert!(released && !held.primary.down, "the drag ended");
        assert!(!secondary, "the secondary's click past the bound was dropped");
    }

    /// An adapter's keys are bounded as keys given whole are: past `MAX_HELD_KEYS`, a key is
    /// dropped with its own text, and its place is one `take_back` passes over.
    #[test]
    fn an_adapters_keys_are_bounded_as_keys_given_whole_are() {
        let mut q = InputQueue::new();
        for _ in 0..MAX_HELD_KEYS {
            q.key(Key::A, Modifiers::NONE);
            q.key_text("a".into(), Modifiers::NONE);
        }
        let at = q.key(Key::B, Modifiers::NONE);
        q.key_text("b".into(), Modifiers::NONE);
        q.take_back(at);
        q.text("c".into(), Modifiers::NONE);
        let mut held = UiInput::default();
        let mut typed = String::new();
        while q.has_events() {
            for e in q.take(&mut held).events {
                if let InputEvent::Text(t) = e {
                    typed.push_str(&t);
                }
            }
        }
        assert_eq!(typed, format!("{}c", "a".repeat(MAX_HELD_KEYS)));
    }

    fn keys_of(i: &UiInput) -> Vec<Key> {
        i.events.iter().filter_map(|e| if let InputEvent::Key(k) = e { Some(*k) } else { None }).collect()
    }

    /// A key dropped as a frame's last event (a repeat while one waits, or a key past
    /// `MAX_HELD_KEYS`) drops its own text, not text typed in a frame after it.
    #[test]
    fn text_after_a_key_dropped_last_in_a_frame_is_typed() {
        use crate::access::Role;
        use crate::harness::Harness;
        let backspaces = UiInput { events: vec![InputEvent::Key(Key::Backspace); 2], key_repeats: vec![0, 1], ..Default::default() };
        let ends = UiInput { events: vec![InputEvent::Key(Key::End); MAX_HELD_KEYS + 1], ..Default::default() };
        // (Clicked, the field selects everything: Backspace deletes it, End goes to the end)
        for (name, keys, want) in [("a repeat dropped", backspaces, "é"), ("a key past the bound", ends, "abcé")] {
            let mut h = Harness::new_state(|ui, s: &mut String| _ = ui.text_edit(s, "Name"), "abc".to_string());
            h.click(Role::TextInput, "Name");
            h.run(keys);
            h.run(UiInput { events: vec![InputEvent::Text("é".into())], ..Default::default() });
            while h.ctx().has_held_input() {
                h.step();
            }
            assert_eq!(h.state(), want, "{name}");
        }
    }

    /// A button change given a time (`button_timed`, and `frame`'s, a frame's own time) is
    /// timed by it in the frame that takes it, however much later; one given none, or a time
    /// that isn't a number or is after the frame's, by the frame.
    #[test]
    fn a_button_change_that_waited_keeps_the_time_it_happened() {
        let none = Modifiers::NONE;
        let mut q = InputQueue::new();
        let mut held = UiInput::default();
        q.key(Key::A, none);
        q.button_timed(true, true, none, None, 0.5);
        q.button_timed(true, false, none, None, 0.6);
        q.button(false, true, none, None);
        q.button(false, false, none, None);
        q.button_timed(true, true, none, None, f64::NAN);
        q.button(true, false, none, None);
        q.button_timed(true, true, none, None, 9.0);
        let mut seen = Vec::new();
        let mut t = 1.0;
        while q.has_events() {
            held.time = t;
            let f = q.take(&mut held);
            seen.push((f.button_time, f.click_time()));
            t += 1.0;
        }
        assert_eq!(seen[..3], [(None, 1.0), (Some(0.5), 0.5), (None, 3.0)], "the key's frame, the click's, the secondary's click");
        assert!(seen[3].0.unwrap().is_nan() && seen[3].1 == 4.0, "not a number: the frame's");
        assert_eq!(seen[4], (Some(9.0), 5.0), "after the frame: the frame's");
        held.time = 6.0;
        assert_eq!(q.take(&mut held).button_time, None, "a frame with no button change has none");
        // A frame's input given whole: its buttons are timed by its own time
        let click = ButtonState { down: false, pressed: true, released: true };
        q.key(Key::B, none);
        let f = q.frame(UiInput { primary: click, time: 7.0, ..Default::default() }, [false; 2]);
        assert_eq!((f.primary.pressed, f.button_time), (false, None), "B's frame");
        let f = q.take(&mut UiInput { time: 8.0, ..Default::default() });
        assert_eq!((f.primary.pressed, f.button_time, f.click_time()), (true, Some(7.0), 7.0));
    }

    /// The paste shortcut's text is a frame of its own, with what was typed after the shortcut
    /// in the frames after it, whether that came before the clipboard answered or after.
    #[test]
    fn what_follows_pasted_text_is_framed_alike_whenever_the_clipboard_answers() {
        // (2026-12-03 review: a key typed after the clipboard answered shared the pasted text's
        // frame, and one typed before had a frame of its own)
        let ctrl = Modifiers::COMMAND;
        let none = Modifiers::NONE;
        let typed = |q: &mut InputQueue| {
            q.key(Key::R, none);
            q.key_text("r".into(), none);
            q.text("ü".into(), none);
        };
        let mut frames_seen = Vec::new();
        for typed_first in [true, false] {
            let mut q = InputQueue::new();
            q.key(Key::V, ctrl);
            if typed_first {
                typed(&mut q);
            }
            let mut held = UiInput::default();
            assert_eq!(q.take(&mut held).events, [InputEvent::Key(Key::V)]);
            assert!(q.wants_paste().is_some());
            q.paste("p".into());
            if !typed_first {
                typed(&mut q);
            }
            frames_seen.push(frames(&mut q).into_iter().map(|f| f.0).collect::<Vec<_>>());
        }
        let want = vec![vec![InputEvent::Paste("p".into())], vec![InputEvent::Key(Key::R), InputEvent::Text("r".into())], vec![InputEvent::Text("ü".into())]];
        assert_eq!(frames_seen, [want.clone(), want]);
    }

    /// A frame's input given whole with the time its buttons changed (`UiInput::button_time`)
    /// keeps that time through the queue, as it does on its own: with keys it splits into
    /// frames, and the click's is still timed by when it happened.
    #[test]
    fn a_hosts_button_time_is_kept_when_its_frame_is_split() {
        // (2026-12-03 review: the queue stamped a frame's buttons with its time, so a host's
        // button_time counted only when the frame had nothing else)
        let click = ButtonState { down: false, pressed: true, released: true };
        for events in [vec![], vec![InputEvent::Key(Key::A)]] {
            let mut q = InputQueue::new();
            let f = q.frame(UiInput { primary: click, button_time: Some(0.05), time: 0.15, events: events.clone(), ..Default::default() }, [false; 2]);
            assert_eq!((f.primary.pressed, f.click_time()), (true, 0.05), "with {events:?}");
        }
    }
    /// The pointer a key's frame sees once a drag's frames have run: where the drag reached, not
    /// back where its press was (Field A "hello world" got "heb" typed at the start).
    #[test]
    fn a_key_after_a_drag_frame_sees_the_pointer_the_drag_reached() {
        let m = Modifiers::NONE;
        let (p1, p2) = (vec2(20.0, 12.0), vec2(400.0, 12.0));
        let mut q = InputQueue::new();
        let mut held = UiInput { pointer: Some(p1), ..Default::default() };
        q.button(true, true, m, Some(p1));
        assert_eq!(q.take(&mut held).pointer, Some(p1));
        held.pointer = Some(p2);
        assert_eq!(q.take(&mut held).pointer, Some(p2), "the drag frame");
        q.key(Key::B, m);
        q.key_text("b".into(), m);
        q.button(true, false, m, Some(p2));
        let f = q.take(&mut held);
        assert_eq!(f.events, vec![InputEvent::Key(Key::B), InputEvent::Text("b".into())]);
        assert_eq!(f.pointer, Some(p2), "the key typed at the end of the drag, not back where it began");
    }

    /// Keys waiting with a button held, through a frame that showed the pointer dragged on, see
    /// it where that frame did.
    #[test]
    fn keys_waiting_through_a_drag_frame_see_the_pointer_it_reached() {
        let m = Modifiers::NONE;
        let (p1, p2) = (vec2(20.0, 12.0), vec2(400.0, 12.0));
        let mut q = InputQueue::new();
        let mut held = UiInput { pointer: Some(p1), ..Default::default() };
        q.button(true, true, m, Some(p1));
        assert_eq!(q.take(&mut held).pointer, Some(p1));
        q.key(Key::A, m);
        q.key(Key::B, m);
        held.pointer = Some(p2);
        let f = q.take(&mut held);
        assert_eq!((f.events[0].clone(), f.pointer), (InputEvent::Key(Key::A), Some(p2)), "A's frame: the pointer dragged on");
        q.button(true, false, m, Some(p2));
        let f = q.take(&mut held);
        assert_eq!((f.events[0].clone(), f.pointer), (InputEvent::Key(Key::B), Some(p2)), "B's frame: not back where the press was");
    }

    /// The paste shortcut's text, put in front of what waits when it comes, has its place kept
    /// within the bound: at most `MAX_HELD_FRAMES` frames wait, and two more for the buttons'
    /// releases.
    #[test]
    fn frames_waiting_bound_holds_with_a_paste() {
        let m = Modifiers::NONE;
        let mut q = InputQueue::waiting_for_paste();
        let mut held = UiInput::default();
        q.key(Key::V, Modifiers::COMMAND);
        q.button(true, true, m, Some(vec2(1.0, 1.0)));
        q.button(false, true, m, Some(vec2(1.0, 1.0)));
        while q.frames_waiting() < MAX_HELD_FRAMES {
            q.push(InputEvent::AltTapped);
        }
        q.take(&mut held);
        let id = q.wants_paste().unwrap();
        assert_eq!(q.frames_waiting(), MAX_HELD_FRAMES, "the paste's place counts");
        q.push(InputEvent::AltTapped);
        q.button(true, false, m, Some(vec2(1.0, 1.0)));
        q.button(false, false, m, Some(vec2(1.0, 1.0)));
        assert!(q.paste_reply(id, Some("p".into())));
        assert_eq!(q.frames_waiting(), MAX_HELD_FRAMES + 2);
        let mut events = Vec::new();
        while q.has_events() {
            events.extend(q.take(&mut held).events);
        }
        assert_eq!(events.first(), Some(&InputEvent::Paste("p".into())), "pasted first");
        assert_eq!(events.iter().filter(|e| **e == InputEvent::AltTapped).count(), MAX_HELD_FRAMES - 3, "the tap past the bound dropped");
        assert!(!held.primary.down && !held.secondary.down, "both releases waited");
    }


    /// A key taken back by the input method takes what it told of its frame with it: the paste
    /// shortcut leaves no frame of its own, and a repeat taken back doesn't drop the next
    /// (2026-12-03: both stayed set).
    #[test]
    fn a_key_taken_back_takes_its_paste_and_repeat_with_it() {
        let mut q = InputQueue::new();
        let at = q.key(Key::V, Modifiers::COMMAND);
        q.take_back(at);
        assert_eq!(q.frames_waiting(), 0, "no frame left for the paste");
        let at = q.key_repeat(Key::A, Modifiers::NONE).expect("a repeat");
        q.take_back(at);
        assert!(q.key_repeat(Key::A, Modifiers::NONE).is_some(), "the next repeat isn't dropped");
    }
}
