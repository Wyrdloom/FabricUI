//! Collects GTK's input between frames as a `UiInput`, as `fabric_ui::winit_input` does for winit.
//! It takes GDK's values (positions, button numbers, keyvals, modifier states), not GTK's event
//! types, so it's tested without a display; `FabricArea` feeds it from a widget's signals.

use crate::convert::{self, Scroll};
use fabric_ui::{AccessAction, AltTap, Context, Id, Ime, ImeChange, ImeGuard, InputEvent, InputQueue, Key, Modifiers, PasteId, TabOut, UiInput, vec2};
use std::collections::VecDeque;

/// Where a key press put its `Key` event in the queue, so it can be taken back when the input
/// method turns out to be composing with that key, and whether the input method was composing
/// when it was pressed.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct KeyMark {
    at: Option<(usize, usize)>,
    composing: bool,
    /// The key's hardware keycode.
    keycode: u16,
}

/// GTK's input since the last frame.
///
/// Events can come faster than frames, and reach the UI in the order they happened: a frame
/// ends wherever one could change where the next goes (each key press, a screen reader's
/// request, Alt tapped, a mouse button, the modifiers changing, the wheel turned somewhere else,
/// the paste shortcut; see
/// `fabric_ui::InputQueue`), and what follows waits for a
/// frame of its own: `has_events` says another frame is wanted. Input after the paste shortcut
/// also waits for the clipboard's text (`paste_reply`).
pub struct GtkInput {
    /// The pointer, buttons, modifiers held now (the frame's events are in `queue`).
    input: UiInput,
    queue: InputQueue,
    /// What the input method composes and types, kept from the field it no longer is for
    /// (`ImeGuard`), and whether it's composing (a preedit that isn't empty).
    ime: ImeGuard,
    /// Whether Alt is being tapped alone (`InputEvent::AltTapped`).
    alt_tap: AltTap,
    /// The buttons down, as their events said (primary, secondary).
    held: [bool; 2],
    /// A key is being handed to the input method (between `key_pressed` and `key_filtered`), and
    /// whether it typed anything meanwhile.
    filtering: Option<bool>,
    /// The key being handed to the input method has its `Key` in the queue: what the input
    /// method sends meanwhile, and the key's text, are its own and share its frame.
    key_queued: bool,
    touched: bool,
    /// The widget a screen reader's Focus or Click in the frame last taken was for (see
    /// `takes_focus`).
    access_focus: Option<Id>,
    /// Screen readers' Focus and Click requests handed to the queue, and how many of them have
    /// run (see `focus_requests_run`).
    focus_requests: (u64, u64),
    /// The input method is being reset (`ime_resetting`).
    resetting: bool,
    /// The input method answered (typed or composed) while it had the key being handed to it.
    answered: bool,
    /// The input method took a key (its hardware keycode) and hasn't answered yet: an
    /// asynchronous one (IBus, Fcitx) puts it back, types or composes later, and what came
    /// after the key waits for that (see `ime_owes`).
    owed: Option<u16>,
}

impl Default for GtkInput {
    fn default() -> GtkInput {
        GtkInput { input: UiInput::default(), queue: InputQueue::waiting_for_paste(), ime: ImeGuard::default(), alt_tap: AltTap::default(), held: [false; 2], filtering: None, key_queued: false, touched: false, access_focus: None, focus_requests: (0, 0), resetting: false, answered: false, owed: None }
    }
}

impl GtkInput {
    pub fn new() -> GtkInput {
        GtkInput::default()
    }

    /// The pointer moved to `(x, y)` in the widget, in points (GDK's widget coordinates are
    /// already in points: the scale factor is apart).
    pub fn pointer_moved(&mut self, x: f64, y: f64) {
        self.touched = true;
        self.input.pointer = Some(vec2(x as f32, y as f32));
        self.input.popup_pointer = None;
    }

    /// The pointer moved to `(x, y)` on popup `id`'s own surface, from its top left, in points
    /// (with `Context::set_separate_popups`, the popup shown in a widget of its own): only that
    /// popup's widgets see it, wherever it is in the frame (`UiInput::popup_pointer`).
    pub fn pointer_moved_on_popup(&mut self, id: Id, x: f64, y: f64) {
        self.touched = true;
        self.input.pointer = None;
        self.input.popup_pointer = Some((id, vec2(x as f32, y as f32)));
    }

    /// The pointer left popup `id`'s own surface: it's nowhere, unless it has come elsewhere
    /// already (into the widget, or another popup).
    pub fn pointer_left_popup(&mut self, id: Id) {
        if self.input.popup_pointer.is_some_and(|(on, _)| on == id) {
            self.pointer_left();
        }
    }

    /// The widget moved by `(dx, dy)` points in its window (GTK placed it again, as when a drawer
    /// it holds is sized by its own edge) while the pointer stayed: the pointer is elsewhere in
    /// the widget's points, where the next motion event would put it. Otherwise a frame drawn
    /// before that event has the pointer at its old place in the widget, so somewhere else in the
    /// window, and a drag that sizes the widget chases itself.
    pub fn widget_moved(&mut self, dx: f64, dy: f64) {
        if let Some(p) = self.input.pointer {
            self.touched = true;
            self.input.pointer = Some(p - vec2(dx as f32, dy as f32));
        }
    }

    /// Popup `id` was drawn `(dx, dy)` points from where the frame before drew it (dragged by its
    /// own header, say) while the pointer stayed: the pointer, and the places waiting, on its
    /// surface are that much the other way from its top left, as the next frames take them.
    /// Otherwise each frame drawn before the next motion event moves a dragged popup on by as
    /// much again, and it chases the pointer about the window.
    pub fn popup_moved(&mut self, id: Id, dx: f64, dy: f64) {
        let by = vec2(dx as f32, dy as f32);
        if let Some((on, local)) = self.input.popup_pointer.filter(|(on, _)| *on == id) {
            self.touched = true;
            self.input.popup_pointer = Some((on, local - by));
        }
        self.queue.popup_moved(id, by);
    }

    /// The pointer left the widget.
    pub fn pointer_left(&mut self) {
        self.touched = true;
        self.input.pointer = None;
        self.input.popup_pointer = None;
    }

    /// GDK's mouse button `button` (1 primary, 3 secondary) went down or up. GTK sends a second
    /// press event for a double click (and a third for a triple one) after the ordinary presses:
    /// leave those out, since Fabric UI counts clicks itself. Returns whether the button is one
    /// Fabric UI uses; another's press only counts, so clicks either side of it aren't a double
    /// click.
    /// Any button pressed means Alt held isn't tapped alone, one Fabric UI doesn't use too.
    /// It's timed by the frame that takes it: `button_timed` says when it happened.
    pub fn button(&mut self, button: u32, down: bool) -> bool {
        self.button_at(button, down, None)
    }

    /// As `button`, when it happened at `time` seconds, on the clock frames are taken with
    /// (`take`): double clicks are timed by it, however long it waited for a frame.
    pub fn button_timed(&mut self, button: u32, down: bool, time: f64) -> bool {
        self.button_at(button, down, Some(time))
    }

    fn button_at(&mut self, button: u32, down: bool, time: Option<f64>) -> bool {
        if down {
            self.alt_tap.other_pressed();
        }
        let Some(primary) = convert::used_button(button) else {
            // (Only counted, for double clicks)
            if down {
                self.touched = true;
                self.queue.other_press();
            }
            return false;
        };
        self.touched = true;
        self.held[usize::from(!primary)] = down;
        // With the modifiers held now, and where the pointer is now, not when the frame runs
        let (m, at) = (self.input.modifiers, self.input.pointer);
        match (self.input.popup_pointer, time) {
            (Some((id, local)), time) => self.queue.button_on_popup(primary, down, m, id, local, time),
            (None, Some(t)) => self.queue.button_timed(primary, down, m, at, t),
            (None, None) => self.queue.button(primary, down, m, at),
        }
        true
    }

    /// Lets go of the buttons held, for those whose release won't come here: at no place, so
    /// it ends a drag but clicks nothing (the user never let go here; GTK's own buttons cancel).
    fn release(&mut self, which: impl Fn(bool) -> bool) {
        for primary in [true, false] {
            let held = &mut self.held[usize::from(!primary)];
            if *held && which(primary) {
                *held = false;
                self.touched = true;
                self.queue.button(primary, false, self.input.modifiers, None);
            }
        }
    }

    /// GDK's state from the pointer moving: a button it says isn't held any more was let go where
    /// this widget didn't see it (another grab took the pointer, the widget was hidden).
    pub fn buttons_in_state(&mut self, state: u32) {
        self.release(|primary| state & convert::button_mask(primary) == 0);
    }

    /// The widget's pointer grab was broken (another window or a popup took it): the buttons held
    /// are let go elsewhere, and their releases never come here.
    pub fn grab_broken(&mut self) {
        self.release(|_| true);
    }

    /// Alt held while scrolling isn't tapped.
    pub fn scroll(&mut self, s: Scroll) {
        self.touched = true;
        self.alt_tap.other_pressed();
        // Where the pointer is now, not when the frame runs
        match self.input.popup_pointer {
            Some((id, local)) => self.queue.wheel_on_popup(convert::scroll_delta(s), self.input.modifiers, id, local),
            None => self.queue.wheel(convert::scroll_delta(s), self.input.modifiers, self.input.pointer),
        }
    }

    /// GDK's modifier state, from any event that has one.
    pub fn set_modifiers(&mut self, state: u32) {
        self.input.modifiers = convert::modifiers(state);
    }

    fn push(&mut self, e: InputEvent) {
        self.touched = true;
        self.queue.push(e);
    }

    /// The input method's event: while it has a key (`key_pressed` to `key_filtered`), that
    /// key's own, sharing its frame.
    fn ime_event(&mut self, ime: Ime) {
        self.touched = true;
        if self.filtering.is_some() && self.key_queued {
            self.queue.key_ime(ime);
        } else {
            self.queue.push(InputEvent::Ime(ime));
        }
    }

    /// Text typed, with the modifiers held now: while a key is handled (`key_pressed` to
    /// `key_filtered`), that key's own, sharing its frame.
    fn text(&mut self, text: String, own: bool) {
        self.touched = true;
        if own {
            self.queue.key_text(text, self.input.modifiers);
        } else {
            self.queue.text(text, self.input.modifiers);
        }
    }

    /// A key went down: its keyval, hardware keycode, and GDK's state from before it. Adds its
    /// `Key`, which `key_filtered` takes back when the input method was or begins composing with
    /// it. Next, hand the key to the input method (never a shortcut: those are the UI's, even
    /// while composing), then call `key_filtered`. A key pressed while `focus_may_change` is
    /// for the widget focused once what waits has run: hold it until then (`HeldEvents`).
    ///
    /// An asynchronous input method (IBus, Fcitx) takes every key, and puts back those it doesn't
    /// want as new key events later: the key is the UI's then, when it comes back and isn't
    /// taken, so each key reaches the UI once.
    pub fn key_pressed(&mut self, keyval: u32, keycode: u16, state: u32) -> KeyMark {
        self.touched = true;
        if convert::is_alt(keyval) {
            let before = convert::modifiers(state);
            self.alt_tap.alt_pressed(before.shift || before.ctrl);
        } else {
            self.alt_tap.other_pressed();
        }
        self.set_modifiers(convert::state_after_key(keyval, state, true));
        self.filtering = Some(false);
        // (A key handled is the one owed, put back, or one after the wait was given up)
        (self.answered, self.owed) = (false, None);
        let composing = self.ime.composing();
        self.key_queued = false;
        let Some(k) = convert::key_of(keyval, keycode, convert::is_shortcut(self.input.modifiers)) else { return KeyMark { at: None, composing, keycode } };
        self.key_queued = true;
        // Shortcuts never go to the input method, so the paste shortcut is never taken back
        KeyMark { at: Some(self.queue.key(k, self.input.modifiers)), composing, keycode }
    }

    /// What became of a key press: `taken` when the input method took it (its text comes by
    /// `commit`), else `unicode` is the key's character, typed unless a shortcut is held.
    pub fn key_filtered(&mut self, mark: KeyMark, taken: bool, unicode: Option<char>) {
        let typed = self.filtering.take() == Some(true);
        let answered = std::mem::take(&mut self.answered);
        if taken {
            // Taken with no answer yet: an asynchronous input method answers later, as new
            // events, and what came after the key waits for it (see `ime_owes`)
            if !answered {
                self.owed = Some(mark.keycode);
            }
            // The key is the input method's, not the UI's, when it's composing (or began to), or
            // typed nothing while it had the key: an asynchronous one puts back a key it doesn't
            // want, to come here again. A key typed through one that answers at once (GTK's
            // simple input method) is the UI's too
            if (mark.composing || self.ime.composing() || !typed)
                && let Some(at) = mark.at
            {
                self.queue.take_back(at);
            }
            return;
        }
        if let Some(c) = unicode
            && !c.is_control()
            && !convert::is_shortcut(self.input.modifiers)
        {
            self.text(c.to_string(), mark.at.is_some());
        }
    }

    /// A key went up (only the modifiers it changes matter, and Alt tapped alone).
    pub fn key_released(&mut self, keyval: u32, state: u32) {
        self.set_modifiers(convert::state_after_key(keyval, state, false));
        if convert::is_alt(keyval) && self.alt_tap.alt_released() {
            self.push(InputEvent::AltTapped);
        }
    }

    /// The input method's text being composed changed (its caret in characters). Dropped while
    /// it may still be for a field that no longer has focus (see `ImeGuard`).
    pub fn preedit(&mut self, text: &str, cursor: i32) {
        self.ime_answered();
        let was_composing = self.ime.composing();
        if !self.ime.preedit(text) {
            return;
        }
        self.touched = true;
        // Nothing composed and nothing to clear: an input method saying so changes nothing
        if text.is_empty() && !was_composing {
            return;
        }
        self.ime_event(convert::preedit(text, cursor));
    }

    /// The input method typed `text`: composed text ends composing; any other is a key's text
    /// (GTK's simple input method types every character this way). Dropped while it may still
    /// be what it composed for a field that no longer has focus (see `ImeGuard`).
    pub fn commit(&mut self, text: &str) {
        self.ime_answered();
        let composing = self.ime.composing();
        if !self.ime.commit(text) {
            return;
        }
        if let Some(typed) = &mut self.filtering {
            *typed = true;
        }
        if composing {
            self.ime_event(Ime::Commit(text.to_string()));
        } else {
            self.text(text.to_string(), self.filtering.is_some() && self.key_queued);
        }
    }

    /// The input method answered: for the key being handed to it, or the one it owes.
    fn ime_answered(&mut self) {
        self.answered |= self.filtering.is_some();
        self.owed = None;
    }

    /// The input method changed after a frame (`ImeFocus::frame`): turned on, or off, or moved
    /// straight to another text field. Call it as the frame ends, before resetting the input
    /// method for `Off` and `Moved` (`ime_resetting`), so what it still types for the field it
    /// was for is dropped (see `ImeGuard`).
    pub fn ime_changed(&mut self, change: ImeChange) {
        match change {
            ImeChange::On => self.push(InputEvent::Ime(Ime::Enabled)),
            ImeChange::Off => {
                self.ime.target_changed();
                self.push(InputEvent::Ime(Ime::Disabled));
            }
            // A preedit waiting behind what moved focus would be shown in the field focused now,
            // and the input method's own empty one after the reset is dropped: this clears it
            ImeChange::Moved => {
                if self.ime.target_changed() {
                    self.push(InputEvent::Ime(Ime::Preedit { text: String::new(), cursor: None }));
                }
            }
            ImeChange::Same => {}
        }
    }

    /// The input method is being reset (`on` until it's done), as focus left the text field it
    /// was for: what it types or composes meanwhile is the reset's, dropped.
    pub fn ime_resetting(&mut self, on: bool) {
        self.resetting = on;
        self.ime.resetting(on);
    }

    /// Whether the input method's signal coming now is for the key being handed to it
    /// (`key_pressed` to `key_filtered`: that key's own text, sharing its frame) or the reset's
    /// (`ime_resetting`, dropped): either way it's given now, never held behind other events
    /// (see `HeldEvents::ime`).
    pub fn ime_now(&self) -> bool {
        self.filtering.is_some() || self.resetting
    }

    /// Whether the input method took a key and its answer is still to come: an asynchronous
    /// one (IBus, Fcitx) puts back a key it doesn't want as a new key event, or types or
    /// composes, on a later turn of the main loop. Until then, or the next frame (in case it
    /// swallowed the key), what came after that key waits behind it (`HeldEvents`): handled
    /// first, a click after it would move focus before the key it put back reaches the UI,
    /// typed into the field clicked (2026-12-03 review).
    pub fn ime_owes(&self) -> bool {
        self.owed.is_some()
    }

    /// What a key press event is (`HeldEvents::key` says it as `kind`) when it's the key the
    /// input method owes (`ime_owes`), at hardware keycode `keycode`: that key put back,
    /// handed on at once (`Held::PutBack`).
    #[cfg_attr(not(all(target_os = "linux", feature = "gtk")), allow(dead_code))]
    pub(crate) fn put_back(&self, keycode: u16, kind: Held) -> Held {
        if kind.is_key_press() && self.owed == Some(keycode) { Held::PutBack } else { kind }
    }

    /// Keyboard focus came into the widget from GTK's other widgets by Tab (`backward` for
    /// Shift+Tab): a Tab of its own goes to the UI, focusing its first widget (or last). Call
    /// `Context::surrender_focus` first, so it starts from neither end (see `focus_entered`).
    pub fn tab_entered(&mut self, backward: bool) {
        self.touched = true;
        self.queue.key(Key::Tab, Modifiers { shift: backward, ..Modifiers::default() });
    }

    /// The widget lost keyboard focus: no modifier is known to be held any more (their releases go
    /// elsewhere, so an Alt held isn't tapped), and composing stops.
    pub fn focus_lost(&mut self) {
        self.touched = true;
        self.input.modifiers = Modifiers::default();
        self.alt_tap.focus_changed();
        if self.ime.composing() {
            self.preedit("", 0);
        }
    }

    /// Clipboard text to paste: see `InputQueue::paste`.
    pub fn paste(&mut self, text: String) {
        self.touched = true;
        self.queue.paste(text);
    }

    /// The frame last taken ended with the paste shortcut: ask the clipboard for the widget
    /// focused now (`Context::focused`), and give its answer to `paste_reply`. Input after the
    /// shortcut waits for it, so give up (`paste_reply` with no text) if it takes too long.
    pub fn wants_paste(&self) -> Option<PasteId> {
        self.queue.wants_paste()
    }

    /// The clipboard answered paste `id`, asked for while `asked_for` had focus: its text (None
    /// to give it up) is pasted only when that widget still has it (`focused`, as the last frame
    /// left it), since it's the field's that asked, not another's. It goes before the input
    /// that waited for it. Returns whether that input goes on now (false for a paste given up
    /// already, whose text is dropped).
    pub fn paste_reply(&mut self, id: PasteId, asked_for: Option<Id>, focused: Option<Id>, text: Option<String>) -> bool {
        let text = text.filter(|_| asked_for.is_some() && asked_for == focused);
        let went_on = self.queue.paste_reply(id, text);
        self.touched |= went_on;
        went_on
    }

    /// Whether an event waiting may move focus (any key, a mouse button, a screen reader's
    /// request, Alt tapped): a key pressed now is for the widget focused after it, whose input
    /// method isn't known yet (see `InputQueue::focus_may_change`).
    pub fn focus_may_change(&self) -> bool {
        self.queue.focus_may_change()
    }

    /// Adds a screen reader's request. Only the newest wait while no frame runs (the window
    /// hidden), as a screen reader can keep asking meanwhile (see `InputQueue::access`).
    pub fn access_request(&mut self, r: fabric_ui::AccessRequest) {
        self.touched = true;
        if matches!(r.action, AccessAction::Focus | AccessAction::Click) {
            self.focus_requests.0 += 1;
        }
        self.queue.access(r);
    }

    /// Files dragged in from another app were let go at `(x, y)` in the widget, in points.
    pub fn files_dropped(&mut self, files: Vec<std::path::PathBuf>, x: f64, y: f64) {
        self.touched = true;
        let at = vec2(x as f32, y as f32);
        self.input.pointer = Some(at);
        self.input.popup_pointer = None;
        self.queue.push(InputEvent::Dropped { files, at: Some(at) });
    }

    /// Whether the UI is being used: any input since the last `take`, or a button held.
    pub fn touched(&self) -> bool {
        self.touched || self.input.primary.down || self.input.secondary.down
    }

    /// This frame's input, stamped `time` seconds: the first batch of events (see `GtkInput`).
    /// What happened is cleared after; what's held (buttons, the pointer, modifiers) stays.
    pub fn take(&mut self, time: f64) -> UiInput {
        self.input.time = time;
        // (What waits for the input method's answer goes on with this frame, at most)
        self.owed = None;
        let out = self.queue.take(&mut self.input);
        self.touched = self.queue.has_events();
        let focus_request = |e: &InputEvent| match e {
            InputEvent::Access(r) if matches!(r.action, AccessAction::Focus | AccessAction::Click) => Some(r.target),
            _ => None,
        };
        self.access_focus = out.events.iter().find_map(focus_request);
        self.focus_requests.1 += out.events.iter().filter(|e| focus_request(e).is_some()).count() as u64;
        // (The queue drops the oldest requests while too many wait: with none waiting, every one
        // handed has run or gone)
        if !self.queue.focus_may_change() {
            self.focus_requests.1 = self.focus_requests.0;
        }
        out
    }

    /// Whether the widget takes GTK's keyboard focus after the frame last taken, `focused` the
    /// UI's widget focused after it (`Context::focused`): a screen reader's Focus or Click moved
    /// focus to the widget it was for, as a click does, and keys go where it went.
    pub fn takes_focus(&self, focused: Option<Id>) -> bool {
        self.access_focus.is_some() && self.access_focus == focused
    }

    /// How many screen readers' Focus and Click requests have run (or were dropped, waiting),
    /// counted in the order they were handed (`access_request`): the request handed `n`th has
    /// once this is `n` or more.
    pub fn focus_requests_run(&self) -> u64 {
        self.focus_requests.1
    }

    /// How many screen readers' Focus and Click requests were handed (`access_request`).
    pub fn focus_requests_handed(&self) -> u64 {
        self.focus_requests.0
    }

    /// Where GTK moves keyboard focus on after the frame last taken, which Tab took past the UI's
    /// first or last widget (`FrameOutput::tab_out`): nowhere while a mouse press waits for a
    /// frame, as the press (in the UI, after the Tab) brings focus back here, and the keys
    /// after it are this widget's.
    pub fn tab_out(&self, tab_out: Option<TabOut>) -> Option<TabOut> {
        tab_out.filter(|_| !self.queue.press_waits())
    }

    /// Events are waiting for a frame of their own.
    pub fn has_events(&self) -> bool {
        self.queue.has_events()
    }
}

/// Keyboard focus came into the widget by Tab (`backward` for Shift+Tab): the UI focuses its
/// first widget (or last) next frame, whichever had focus before.
// (Used by the window, which is Linux only: elsewhere these are unused, 2026-12-03)
#[cfg_attr(not(all(target_os = "linux", feature = "gtk")), allow(dead_code))]
pub(crate) fn focus_entered(ctx: &mut Context, input: &mut GtkInput, backward: bool) {
    if let Some(f) = ctx.focused() {
        ctx.surrender_focus(f);
    }
    input.tab_entered(backward);
}

/// What an event held is, for when it may go on (see `HeldEvents`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[cfg_attr(not(all(target_os = "linux", feature = "gtk")), allow(dead_code))]
pub(crate) enum Held {
    /// A key pressed that puts its `Key` in the queue (see `HeldEvents::key`).
    KeyPress,
    /// A key pressed, or held repeating, that names no `Key` (a modifier, Alt, a character
    /// `Key` has no name for): held as a key press is, for the input method, but it puts no key
    /// in the queue, so it's never dropped for `MAX_HELD_KEYS`.
    OtherKey,
    /// Alt pressed, as `OtherKey`: tapped alone, it's a frame of its own.
    Alt,
    /// A key held pressed again by the system's repeat: its hardware keycode, and the modifiers
    /// held (see `HeldEvents::key`).
    KeyRepeat(u16, Modifiers),
    KeyRelease,
    /// A mouse button pressed, which may focus the widget again.
    Press,
    /// A screen reader's request: a frame of its own. `true` for a Focus or Click, which
    /// focuses the widget again, as a press does (see `Held::access`). At most
    /// `MAX_ACCESS_REQUESTS` are held: the oldest go.
    Access(bool),
    /// Anything else (the pointer moving, a button let go, scrolling, focus, the input method's
    /// signals).
    Other,
    /// The key press the input method owes, put back (`GtkInput::put_back`): never held.
    PutBack,
}

/// Events held back, in order: a key pressed while `GtkInput::focus_may_change` must reach the
/// input method of the widget focused once what waits has run, not the one focused now, and
/// everything after it waits behind it: GDK's events, and what isn't one (a screen reader's
/// requests, the input method's signals, focus coming in by Tab), so none gets ahead of a key
/// typed before it. That's while any key waits too, not only Tab or a
/// click: Escape closing a menu, Enter confirming a dialog, an arrow or a shortcut can move
/// focus to a widget whose input method is off where the last was on, or the other way. So a
/// key typed faster than frames reaches the input method a frame later. Everything waits too
/// while an asynchronous input method owes the answer for a key it took (`GtkInput::ime_owes`),
/// until the key comes back (`Held::PutBack`, handed on at once) or it types or composes
/// (`ime`), or the next frame. `T` is GDK's event (anything, in the tests).
///
/// A key held repeats faster than slow frames run, one key a frame, so its repeats would pile up
/// here and go on acting long after it's let go: a repeat is dropped while a repeat of the same
/// key with the same modifiers is held (as `InputQueue::key_repeat` does). And keys are bounded
/// as the queue bounds them: a key press is dropped, with its text, while `MAX_HELD_KEYS` keys
/// wait, here and in the queue together, and a key, a button pressed or Alt while
/// `MAX_HELD_FRAMES` frames would (counting one for each of those held), as they would be
/// given whole. (A button's release whose press was dropped changes nothing.) A screen reader's
/// request is held as one frame too, and the oldest held goes while `MAX_ACCESS_REQUESTS` are
/// (the queue bounds those with its own as they go on).
#[cfg_attr(not(all(target_os = "linux", feature = "gtk")), allow(dead_code))]
pub(crate) struct HeldEvents<T> {
    held: VecDeque<(T, Held)>,
    /// The keys down (hardware keycodes), as their events came: a press of one is a repeat.
    down: Vec<u16>,
    /// `focus_left` kept the keys behind a screen reader's Focus or Click, which may not bring
    /// focus back (see `after_frame`).
    kept_for: KeptFor,
}

/// The screen reader's Focus or Click `focus_left` kept keys behind.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum KeptFor {
    Nothing,
    /// The first `Held::Access(true)` held.
    Held,
    /// Handed to the queue as the `n`th (`GtkInput::focus_requests_handed`), or 0 when it was
    /// dropped while held.
    Handed(u64),
}

impl<T> Default for HeldEvents<T> {
    fn default() -> HeldEvents<T> {
        HeldEvents { held: VecDeque::new(), down: Vec::new(), kept_for: KeptFor::Nothing }
    }
}

#[cfg_attr(not(all(target_os = "linux", feature = "gtk")), allow(dead_code))]
impl Held {
    fn is_key_press(self) -> bool {
        matches!(self, Held::KeyPress | Held::OtherKey | Held::Alt | Held::KeyRepeat(..) | Held::PutBack)
    }

    /// An event that, handled, starts a frame of its own: a key, a button pressed, Alt (it may
    /// be tapped).
    fn starts_frame(self) -> bool {
        matches!(self, Held::KeyPress | Held::KeyRepeat(..) | Held::Press | Held::Alt | Held::Access(_))
    }

    /// An event that may focus the widget again (see `HeldEvents::focus_left`).
    fn refocuses(self) -> bool {
        matches!(self, Held::Press | Held::Access(true))
    }

    /// What a screen reader's request `r` is.
    pub fn access(r: &fabric_ui::AccessRequest) -> Held {
        Held::Access(matches!(r.action, AccessAction::Focus | AccessAction::Click))
    }

    /// A key press that puts its `Key` in the queue.
    fn is_key(self) -> bool {
        matches!(self, Held::KeyPress | Held::KeyRepeat(..))
    }
}

#[cfg_attr(not(all(target_os = "linux", feature = "gtk")), allow(dead_code))]
impl<T> HeldEvents<T> {
    /// What a key event is, as it comes: `keyval` at hardware keycode `keycode` went down
    /// (`down`) or up, with GDK's `state` from before it. GDK says nothing of repeats: a press of
    /// a key already down, with no release between, is one.
    pub fn key(&mut self, keyval: u32, keycode: u16, state: u32, down: bool) -> Held {
        let was_down = self.down.contains(&keycode);
        if !down {
            self.down.retain(|&k| k != keycode);
            return Held::KeyRelease;
        }
        // (As `GtkInput::key_pressed` finds its `Key`)
        let after = convert::modifiers(convert::state_after_key(keyval, state, true));
        if convert::key_of(keyval, keycode, convert::is_shortcut(after)).is_none() {
            if !was_down {
                self.down.push(keycode);
            }
            return if convert::is_alt(keyval) { Held::Alt } else { Held::OtherKey };
        }
        if was_down {
            return Held::KeyRepeat(keycode, convert::modifiers(state));
        }
        self.down.push(keycode);
        Held::KeyPress
    }

    /// Keyboard focus left the widget: the keys down are let go elsewhere, and their releases
    /// never come here.
    pub fn keys_up(&mut self) {
        self.down.clear();
    }

    /// A GTK grab elsewhere in the app started (`shadowed`: a menu or a modal dialog the app
    /// opened, often on a key's press) or ended: once shadowed, the keys down are let go in the
    /// grab, with no focus leaving the widget, so their releases never come here (and the next
    /// press of one would be taken for a repeat, and dropped while one waits).
    pub fn grab_notify(&mut self, shadowed: bool) {
        if shadowed {
            self.keys_up();
        }
    }

    /// A grab of the widget's was broken: a keyboard grab's keys down are let go where it went.
    /// (A pointer grab says nothing of the keys.)
    pub fn grab_broken(&mut self, keyboard: bool) {
        if keyboard {
            self.keys_up();
        }
    }

    /// An event came: given back to handle now, or held (None): held behind what's held, a key
    /// pressed while `GtkInput::focus_may_change`, and anything while the input method owes an
    /// answer (`GtkInput::ime_owes`) but the key it puts back (`Held::PutBack`). A repeat of a key whose repeat
    /// is held already is dropped (None too), and so is a key while `MAX_HELD_KEYS` keys wait,
    /// held and in the queue, and an event that starts a frame while `MAX_HELD_FRAMES` would.
    pub fn arrived(&mut self, input: &GtkInput, event: T, kind: Held) -> Option<T> {
        // (Ahead of what came after it, as if the input method had never had it)
        if kind == Held::PutBack {
            return Some(event);
        }
        if matches!(kind, Held::KeyRepeat(..)) && self.held.iter().any(|&(_, k)| k == kind) {
            return None;
        }
        if self.held.is_empty() && !input.ime_owes() && !(kind.is_key_press() && input.focus_may_change()) {
            return Some(event);
        }
        let held = |f: fn(Held) -> bool| self.held.iter().filter(|(_, k)| f(*k)).count();
        if kind.is_key() && input.queue.keys_waiting() + held(Held::is_key) >= fabric_ui::MAX_HELD_KEYS {
            return None;
        }
        if kind.starts_frame() && input.queue.frames_waiting() + held(Held::starts_frame) >= fabric_ui::MAX_HELD_FRAMES {
            return None;
        }
        let access = |k: Held| matches!(k, Held::Access(_));
        if access(kind)
            && held(access) >= fabric_ui::MAX_ACCESS_REQUESTS
            && let Some(oldest) = self.held.iter().position(|&(_, k)| access(k))
        {
            // (The request `focus_left` kept keys behind is gone, whatever came after it: the
            // keys go on as if it had run, after the next frame)
            if self.kept_for == KeptFor::Held && self.held.iter().position(|&(_, k)| k == Held::Access(true)) == Some(oldest) {
                self.kept_for = KeptFor::Handed(0);
            }
            self.held.remove(oldest);
        }
        self.held.push_back((event, kind));
        None
    }

    /// The input method's signal came (a preedit, a commit): given back to handle now when it's
    /// for the key being handed to it, the reset's (`GtkInput::ime_now`) or the answer it owes
    /// (`GtkInput::ime_owes`), else as any other event, held behind the keys held before it.
    pub fn ime(&mut self, input: &GtkInput, event: T) -> Option<T> {
        // (Or the answer it owes, ahead of what came after its key)
        if input.ime_now() || input.ime_owes() {
            return Some(event);
        }
        self.arrived(input, event, Held::Other)
    }

    /// The next event held that may be handled now (after a frame, or the input method's
    /// answer it owed), in order.
    pub fn next(&mut self, input: &GtkInput) -> Option<T> {
        if input.ime_owes() {
            return None;
        }
        let &(_, kind) = self.held.front()?;
        if kind.is_key_press() && input.focus_may_change() {
            return None;
        }
        // (Handed to the queue next, as the request after those handed so far)
        if kind == Held::Access(true) && self.kept_for == KeptFor::Held {
            self.kept_for = KeptFor::Handed(input.focus_requests_handed() + 1);
        }
        self.held.pop_front().map(|(e, _)| e)
    }

    /// Keyboard focus left the widget (a Tab past the UI's first or last widget, once its frame
    /// has run): the keys held were typed for the widget focused now, so they're taken out and
    /// given back, in order, to send to the window. Keys after a button pressed here, or a
    /// screen reader's Focus or Click, stay: it may bring focus back (a press does, as it's
    /// handled; a request only when its frame focuses the widget it's for, see `after_frame`).
    /// Other events stay held for this widget.
    pub fn focus_left(&mut self) -> Vec<T> {
        let end = self.held.iter().position(|&(_, kind)| kind.refocuses()).unwrap_or(self.held.len());
        self.kept_for = if self.held.get(end).is_some_and(|&(_, kind)| kind == Held::Access(true)) { KeptFor::Held } else { KeptFor::Nothing };
        let mut keys = Vec::new();
        let mut stay = VecDeque::new();
        for (i, (e, kind)) in std::mem::take(&mut self.held).into_iter().enumerate() {
            if i < end && !matches!(kind, Held::Other | Held::Access(_)) {
                keys.push(e);
            } else {
                stay.push_back((e, kind));
            }
        }
        self.held = stay;
        keys
    }

    /// A frame ran (`input`'s last taken), and the widget has GTK's keyboard focus after it
    /// (`focused`) or not. When `focus_left` kept keys behind a screen reader's Focus or Click,
    /// and that request's frame (not another's before it) didn't bring focus back (a Click on a
    /// button, a Focus on a widget gone), or it was dropped, the keys now first held were typed
    /// for the widget focused elsewhere too: they're given back to send to the window, as
    /// `focus_left` gives them.
    pub fn after_frame(&mut self, input: &GtkInput, focused: bool) -> Vec<T> {
        let done = match self.kept_for {
            // (Dropped while held, for too many held, it's `Handed(0)`: see `arrived`)
            KeptFor::Nothing | KeptFor::Held => false,
            KeptFor::Handed(n) => input.focus_requests_run() >= n,
        };
        if !done {
            return Vec::new();
        }
        self.kept_for = KeptFor::Nothing;
        if focused {
            return Vec::new();
        }
        self.focus_left()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::mask;
    use fabric_ui::{Rect, TabOut, Ui, Vec2};

    /// A context drawing with only its bundled font, never the system's (this crate's tests turn
    /// Fabric UI's `system-fonts` on for the window example), so tests need no fonts installed.
    fn context() -> Context {
        let mut ctx = Context::new();
        ctx.fonts.set_system_fonts(false);
        ctx
    }

    /// What GTK and the frames give `GtkInput`, in order.
    #[derive(Copy, Clone, Debug)]
    enum G {
        /// A key pressed and handed to the input method: `true` when it took the key.
        Key(char, bool),
        Preedit(&'static str),
        Commit(&'static str),
        /// A frame ended with this change of the input method.
        Change(ImeChange),
        /// `reset_ime`'s reset begins (true) or returns.
        Reset(bool),
        /// A frame: what came before it is left out of what's checked.
        Frame,
    }

    /// Plays `steps`, and gives the events after the last `Frame`.
    fn play(steps: &[G]) -> Vec<InputEvent> {
        let mut g = GtkInput::new();
        g.ime_changed(ImeChange::On);
        let mut events = Vec::new();
        for step in steps {
            match *step {
                G::Key(c, taken) => {
                    let mark = g.key_pressed(c as u32, 38, 0);
                    g.key_filtered(mark, taken, Some(c));
                }
                G::Preedit(t) => g.preedit(t, t.chars().count() as i32),
                G::Commit(t) => g.commit(t),
                G::Change(c) => g.ime_changed(c),
                G::Reset(on) => g.ime_resetting(on),
                G::Frame => {
                    while g.has_events() {
                        g.take(1.0);
                    }
                    events.clear();
                    continue;
                }
            }
            while g.has_events() {
                events.extend(g.take(1.0).events);
            }
        }
        events
    }

    #[test]
    fn what_the_input_method_sends_for_a_field_left_never_reaches_the_next() {
        use G::*;
        use ImeChange::{Moved, Off};
        let text = |t: &str| InputEvent::Text(t.into());
        // What was composed is cleared after what waits, as focus leaves it
        let clear = || InputEvent::Ime(Ime::Preedit { text: String::new(), cursor: None });
        // Each ordering GTK's input methods give, from composing in field A to typing after focus
        // moved on (by a frame, then `apply`'s reset)
        let cases: &[(&str, &[G], Vec<InputEvent>)] = &[
            ("a synchronous one types what it composed during the reset", &[Preedit("ni"), Frame, Change(Moved), Reset(true), Commit("你"), Preedit(""), Reset(false), Commit("a")], vec![clear(), text("a")]),
            ("asynchronous IBus Hangul types it after the reset", &[Key('g', true), Preedit("하"), Frame, Change(Moved), Reset(true), Reset(false), Commit("하"), Preedit(""), Key('a', true), Commit("a")], vec![clear(), text("a")]),
            ("turned off while composing (a list's type-ahead focused)", &[Preedit("하"), Frame, Change(Off), Reset(true), Reset(false), Commit("하")], vec![InputEvent::Ime(Ime::Disabled)]),
            ("one that drops it on the reset, then composing anew in B", &[Preedit("ㅎ"), Frame, Change(Moved), Reset(true), Preedit(""), Reset(false), Preedit("ㄱ")], vec![clear(), InputEvent::Ime(Ime::Preedit { text: "ㄱ".into(), cursor: Some((1, 1)) })]),
            ("an on-screen keyboard types into B with no keys", &[Preedit("하"), Frame, Change(Moved), Reset(true), Preedit(""), Reset(false), Commit("x")], vec![clear(), text("x")]),
            ("a key held behind the Tab goes to the input method before its answer to the reset", &[Preedit("하"), Frame, Change(Moved), Reset(true), Reset(false), Key('a', true), Commit("하"), Commit("a")], vec![clear(), text("a")]),
            ("nothing composed at the reset holds nothing back", &[Commit("가"), Frame, Change(Moved), Reset(true), Reset(false), Commit("b")], vec![text("b")]),
            ("only the reset's own typing is dropped", &[Preedit("ㅎ"), Frame, Change(Moved), Reset(true), Reset(false), Commit("ㅎ"), Commit("c")], vec![clear(), text("c")]),
        ];
        for (name, steps, want) in cases {
            assert_eq!(&play(steps), want, "{name}");
        }
    }

    /// Files a file manager drops come in a frame of their own, where they were let go, which is
    /// where the pointer is.
    #[test]
    fn files_dropped_come_where_they_were_let_go() {
        let mut g = GtkInput::new();
        g.files_dropped(vec!["/home/a.png".into()], 30.0, 40.0);
        assert!(g.touched());
        let input = g.take(1.0);
        let at = Some(fabric_ui::vec2(30.0, 40.0));
        assert_eq!(input.events, vec![InputEvent::Dropped { files: vec!["/home/a.png".into()], at }]);
        assert_eq!(input.pointer, at);
    }

    #[test]
    fn a_button_let_go_where_the_widget_does_not_see_it_is_let_go() {
        let mut g = GtkInput::new();
        // Pressed, then the pointer moves with GDK's state still saying it's held: held
        g.button(1, true);
        g.button(3, true);
        g.take(1.0);
        g.take(1.1);
        g.buttons_in_state(mask::BUTTON1 | mask::BUTTON3);
        assert!(!g.has_events());
        // Let go elsewhere: the next motion's state says the secondary isn't held
        g.buttons_in_state(mask::BUTTON1);
        let i = g.take(1.2);
        assert!(i.secondary.released && !i.secondary.down && i.primary.down);
        // Another window took the pointer: the primary is let go
        g.grab_broken();
        let i = g.take(1.3);
        assert!(i.primary.released && !i.primary.down);
        assert!(!g.touched(), "nothing held");
        // The next click is pressed, then released
        g.button(1, true);
        g.button(1, false);
        let click = g.take(1.4).primary;
        assert!(click.pressed && click.released);
        // Nothing held: nothing to let go
        g.grab_broken();
        g.buttons_in_state(0);
        assert!(!g.has_events());
    }

    /// A popup shown in a widget of its own (`Context::set_separate_popups`): the pointer, a
    /// click and the wheel on it reach that popup's widgets where they are in it, though the
    /// popup is outside the widget's own rect (shown over the rest of the window), and the
    /// pointer leaving it is nowhere unless it has come back into the widget.
    #[test]
    fn the_pointer_and_clicks_on_a_popups_own_surface_reach_its_widgets() {
        let names: Vec<String> = (0..30).map(|i| format!("Option {i}")).collect();
        let options: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut ctx = context();
        ctx.set_separate_popups(true);
        // A narrow strip of a window 600 points tall
        ctx.set_window_rect(Some(Rect::from_min_size(Vec2::ZERO, vec2(400.0, 600.0))));
        let screen = Rect::from_min_size(Vec2::ZERO, vec2(150.0, 40.0));
        let mut chosen = 0usize;
        let mut g = GtkInput::new();
        let mut t = 0.0;
        let mut frame = |ctx: &mut Context, g: &mut GtkInput, chosen: &mut usize| {
            loop {
                t += 0.05;
                let out = ctx.run(g.take(t), screen, |ui: &mut Ui| {
                    ui.combo("Pick", chosen, &options);
                });
                if !g.has_events() {
                    return out;
                }
            }
        };
        let out = frame(&mut ctx, &mut g, &mut chosen);
        let combo = out.access.find(fabric_ui::Role::ComboBox, "Pick").unwrap().rect.center();
        g.pointer_moved(f64::from(combo.x), f64::from(combo.y));
        g.button(1, true);
        g.button(1, false);
        frame(&mut ctx, &mut g, &mut chosen);
        let out = frame(&mut ctx, &mut g, &mut chosen);
        let popup = out.popups.first().expect("the list is open on its own").clone();
        assert!(popup.rect.max.y > screen.max.y, "below the strip: {:?}", popup.rect);
        // The pointer leaves the strip for the list's own surface, and clicks an option there
        let option = out.access.find(fabric_ui::Role::ListBoxOption, "Option 3").expect("Option 3 shown").rect.center();
        assert!(!screen.contains(option), "outside the strip");
        let local = option - popup.rect.min;
        g.pointer_left();
        g.pointer_moved_on_popup(popup.id, f64::from(local.x), f64::from(local.y));
        frame(&mut ctx, &mut g, &mut chosen);
        assert_eq!(ctx.input().pointer, Some(option), "the frame has it where it is on the popup");
        g.button(1, true);
        g.button(1, false);
        frame(&mut ctx, &mut g, &mut chosen);
        assert_eq!(chosen, 3);
        frame(&mut ctx, &mut g, &mut chosen);
        // Picking closes it: it takes the pointer no more, at once, and is drawn only while it
        // fades out (stepped to its end through the input's time)
        assert!(!ctx.popup_rects().iter().any(|(id, _)| *id == popup.id), "picking closes it");
        assert!(!ctx.on_popup(option), "taking no input while it fades");
        let mut gone = false;
        for _ in 0..40 {
            if !frame(&mut ctx, &mut g, &mut chosen).popups.iter().any(|p| p.id == popup.id) {
                gone = true;
                break;
            }
        }
        assert!(gone, "drawn no more once faded");
        // Leaving a popup is nowhere, but not once the pointer came back into the widget first
        g.pointer_moved_on_popup(popup.id, 1.0, 1.0);
        g.pointer_left_popup(popup.id);
        frame(&mut ctx, &mut g, &mut chosen);
        assert_eq!(ctx.input().pointer, None);
        g.pointer_moved_on_popup(popup.id, 1.0, 1.0);
        g.pointer_moved(5.0, 5.0);
        g.pointer_left_popup(popup.id);
        frame(&mut ctx, &mut g, &mut chosen);
        assert_eq!(ctx.input().pointer, Some(vec2(5.0, 5.0)));
    }

    #[test]
    fn alt_held_while_scrolling_or_clicking_an_unused_button_is_no_tap() {
        let alt = 0xffe9;
        let mut g = GtkInput::new();
        g.key_pressed(alt, 64, 0);
        g.scroll(Scroll::Down);
        g.key_released(alt, mask::MOD1);
        let events: Vec<_> = std::iter::from_fn(|| g.has_events().then(|| g.take(1.0).events)).flatten().collect();
        assert!(!events.contains(&InputEvent::AltTapped), "{events:?}");
        // The middle button, which Fabric UI doesn't use
        g.key_pressed(alt, 64, 0);
        assert!(!g.button(2, true));
        g.key_released(alt, mask::MOD1);
        assert!(g.take(1.1).events.is_empty());
    }

    #[test]
    fn tab_into_the_widget_focuses_the_first_or_last_and_tab_past_the_end_leaves() {
        let mut ctx = context();
        ctx.tab_wraps = false;
        let mut g = GtkInput::new();
        let rect = Rect::from_min_size(Vec2::ZERO, vec2(300.0, 300.0));
        let frame = |ctx: &mut Context, g: &mut GtkInput, t: f64| {
            let mut ids = Vec::new();
            let out = ctx.run(g.take(t), rect, |ui: &mut Ui| ids = vec![ui.button("One").id, ui.button("Two").id]);
            (ids, out.tab_out)
        };
        let (ids, _) = frame(&mut ctx, &mut g, 1.0);
        // Shift+Tab from the widget before: the last button
        focus_entered(&mut ctx, &mut g, true);
        frame(&mut ctx, &mut g, 1.1);
        assert_eq!(ctx.focused(), Some(ids[1]));
        // Tab past it leaves the UI, for GTK to move focus on
        type_key(&mut g, 0xff09, 23, None);
        assert_eq!(frame(&mut ctx, &mut g, 1.2).1, Some(TabOut::Forward));
        assert_eq!(ctx.focused(), None);
        // Tab from the widget before, though the second button had focus last: the first
        ctx.request_focus(ids[1]);
        focus_entered(&mut ctx, &mut g, false);
        assert_eq!(frame(&mut ctx, &mut g, 1.3).1, None);
        assert_eq!(ctx.focused(), Some(ids[0]));
    }

    /// Composing "ㅎ" in field A, then a click on field B and the input method's next preedit
    /// before a frame: that preedit waits behind the click and is shown in B, and the input
    /// method's empty one after the reset is dropped as stale, so B is cleared after it, before
    /// the keys held behind the click (which B would otherwise take as composing).
    #[test]
    fn a_preedit_waiting_behind_a_click_that_moves_focus_is_cleared_after() {
        let mut ctx = context();
        let rect = Rect::from_min_size(Vec2::ZERO, vec2(300.0, 300.0));
        let mut texts = (String::from("a"), String::from("b"));
        let mut g = GtkInput::new();
        let mut ime = fabric_ui::ImeFocus::default();
        let mut frame = |ctx: &mut Context, g: &mut GtkInput, ime: &mut fabric_ui::ImeFocus, t: f64| {
            let out = ctx.run(g.take(t), rect, |ui: &mut Ui| {
                ui.text_edit(&mut texts.0, "A");
                ui.text_edit(&mut texts.1, "B");
            });
            g.ime_changed(ime.frame(out.ime.is_some(), ctx.focused()));
            out
        };
        let out = frame(&mut ctx, &mut g, &mut ime, 1.0);
        let at = |out: &fabric_ui::FrameOutput, label: &str| out.access.find(fabric_ui::Role::TextInput, label).unwrap().rect.center();
        let (a, b) = (at(&out, "A"), at(&out, "B"));
        let click = |g: &mut GtkInput, p: Vec2| {
            g.pointer_moved(p.x as f64, p.y as f64);
            g.button(1, true);
            g.button(1, false);
        };
        click(&mut g, a);
        frame(&mut ctx, &mut g, &mut ime, 1.1);
        g.preedit("ㅎ", 1);
        frame(&mut ctx, &mut g, &mut ime, 1.2);
        // The click on B, and the preedit behind it
        click(&mut g, b);
        g.preedit("ㅎ", 1);
        frame(&mut ctx, &mut g, &mut ime, 1.3);
        // `apply`'s reset: the input method's empty preedit
        g.ime_resetting(true);
        g.preedit("", 0);
        g.ime_resetting(false);
        let mut t = 1.4;
        let mut out = frame(&mut ctx, &mut g, &mut ime, t);
        while g.has_events() {
            t += 0.1;
            out = frame(&mut ctx, &mut g, &mut ime, t);
        }
        let b_node = out.access.find(fabric_ui::Role::TextInput, "B").unwrap();
        assert_eq!(out.access.focus, Some(b_node.id));
        // Nothing composed shows in B: Backspace deletes
        g.key_pressed(0xff08, 22, 0);
        frame(&mut ctx, &mut g, &mut ime, t + 0.1);
        assert_eq!(texts.1, "", "Backspace reached B");
    }

    /// Tab past the UI's last widget, then a click in the UI, before a frame: GTK moves focus on
    /// for the Tab only when nothing brings it back.
    #[test]
    fn a_middle_press_after_a_tab_out_keeps_gtks_focus_here_as_a_click_does() {
        // (The area takes focus back on any press: a middle press made after the Tab is no less
        // a reason to stay than a click)
        let mut ctx = context();
        ctx.tab_wraps = false;
        let rect = Rect::from_min_size(Vec2::ZERO, vec2(300.0, 300.0));
        let mut g = GtkInput::new();
        let mut text = String::new();
        let mut frame = |ctx: &mut Context, g: &mut GtkInput, t: f64| ctx.run(g.take(t), rect, |ui: &mut Ui| _ = ui.text_edit(&mut text, "Name"));
        let out = frame(&mut ctx, &mut g, 1.0);
        let field = out.access.find(fabric_ui::Role::TextInput, "Name").unwrap();
        ctx.request_focus(field.id);
        frame(&mut ctx, &mut g, 1.1);
        type_key(&mut g, 0xff09, 23, None);
        let p = field.rect.center();
        g.pointer_moved(p.x as f64, p.y as f64);
        g.button(2, true);
        let out = frame(&mut ctx, &mut g, 1.2);
        assert_eq!(out.tab_out, Some(TabOut::Forward), "the Tab's frame");
        assert_eq!(g.tab_out(out.tab_out), None, "a press waits: focus stays here");
    }

    #[test]
    fn a_click_after_a_tab_out_keeps_gtks_focus_here() {
        let mut ctx = context();
        ctx.tab_wraps = false;
        let rect = Rect::from_min_size(Vec2::ZERO, vec2(300.0, 300.0));
        let mut g = GtkInput::new();
        let mut text = String::new();
        let mut frame = |ctx: &mut Context, g: &mut GtkInput, t: f64| ctx.run(g.take(t), rect, |ui: &mut Ui| _ = ui.text_edit(&mut text, "Name"));
        let out = frame(&mut ctx, &mut g, 1.0);
        let field = out.access.find(fabric_ui::Role::TextInput, "Name").unwrap();
        ctx.request_focus(field.id);
        frame(&mut ctx, &mut g, 1.1);
        // Tab alone leaves
        type_key(&mut g, 0xff09, 23, None);
        let out = frame(&mut ctx, &mut g, 1.2);
        assert_eq!(g.tab_out(out.tab_out), Some(TabOut::Forward));
        // Tab, then a click on the field
        frame(&mut ctx, &mut g, 1.3);
        ctx.request_focus(field.id);
        frame(&mut ctx, &mut g, 1.4);
        type_key(&mut g, 0xff09, 23, None);
        let p = field.rect.center();
        g.pointer_moved(p.x as f64, p.y as f64);
        g.button(1, true);
        g.button(1, false);
        let out = frame(&mut ctx, &mut g, 1.5);
        assert_eq!(out.tab_out, Some(TabOut::Forward), "the Tab's frame");
        assert_eq!(g.tab_out(out.tab_out), None, "the click brings focus back");
        frame(&mut ctx, &mut g, 1.6);
        assert_eq!(ctx.focused(), Some(field.id));
    }

    /// A screen reader's Focus or Click that moves focus into the UI: the widget takes GTK's
    /// keyboard focus, so keys go there. Other requests, and frames with none, leave it.
    #[test]
    fn a_screen_readers_focus_or_click_takes_keyboard_focus() {
        use fabric_ui::{AccessAction, AccessRequest};
        let mut ctx = context();
        let rect = Rect::from_min_size(Vec2::ZERO, vec2(300.0, 300.0));
        let mut g = GtkInput::new();
        let mut text = String::new();
        let mut frame = |ctx: &mut Context, g: &mut GtkInput, t: f64| {
            let out = ctx.run(g.take(t), rect, |ui: &mut Ui| {
                ui.text_edit(&mut text, "Name");
                ui.button("Go");
            });
            (g.takes_focus(ctx.focused()), out)
        };
        let (takes, out) = frame(&mut ctx, &mut g, 1.0);
        assert!(!takes);
        let field = out.access.find(fabric_ui::Role::TextInput, "Name").unwrap().id;
        let go = out.access.find(fabric_ui::Role::Button, "Go").unwrap().id;
        // (A button clicked doesn't take the UI's focus: nothing to type into. Nor with the field
        // still focused from before GTK's focus left)
        for (target, action, takes, before) in [(field, AccessAction::ScrollIntoView, false, None), (field, AccessAction::Focus, true, None), (field, AccessAction::Click, true, None), (go, AccessAction::Click, false, None), (go, AccessAction::Click, false, Some(field))] {
            if let Some(f) = ctx.focused() {
                ctx.surrender_focus(f);
            }
            if let Some(f) = before {
                ctx.request_focus(f);
                frame(&mut ctx, &mut g, 1.05);
            }
            g.access_request(AccessRequest { target, action: action.clone() });
            assert_eq!(frame(&mut ctx, &mut g, 1.1).0, takes, "{action:?}");
            assert!(!frame(&mut ctx, &mut g, 1.2).0, "the frame after");
        }
    }

    /// Tab past the UI's last widget, then "a", a screen reader's Focus or Click, and "b", before
    /// the Tab's frame, run as `FabricArea` runs them: "a" goes to the window with the Tab, and
    /// "b" too once the request's frame has run without bringing GTK's focus back (a Click on a
    /// button); a Focus on the field brings it back, and "b" is the field's.
    #[test]
    fn keys_behind_a_screen_readers_request_that_doesnt_refocus_go_to_the_window() {
        // (2026-12-03 review: "b" was handed to the UI, which GTK's focus had left)
        use fabric_ui::{AccessAction, AccessRequest};
        let run = |action: AccessAction, on_field: bool| {
            let mut ctx = context();
            ctx.tab_wraps = false;
            let rect = Rect::from_min_size(Vec2::ZERO, vec2(300.0, 300.0));
            let mut g = GtkInput::new();
            let mut held = HeldEvents::default();
            let mut text = String::new();
            let mut frame = |ctx: &mut Context, g: &mut GtkInput, t: f64| {
                ctx.run(g.take(t), rect, |ui: &mut Ui| {
                    ui.button("Go");
                    ui.text_edit(&mut text, "Name");
                })
            };
            let out = frame(&mut ctx, &mut g, 1.0);
            let field = out.access.find(fabric_ui::Role::TextInput, "Name").unwrap().id;
            let go = out.access.find(fabric_ui::Role::Button, "Go").unwrap().id;
            ctx.request_focus(field);
            frame(&mut ctx, &mut g, 1.1);
            let req = AccessRequest { target: if on_field { field } else { go }, action };
            // The Tab handled at once, the rest held behind it
            assert_eq!(held.arrived(&g, "tab", Held::KeyPress), Some("tab"));
            type_key(&mut g, 0xff09, 23, None);
            for (e, kind) in [("a", Held::KeyPress), ("request", Held::access(&req)), ("b", Held::KeyPress)] {
                assert_eq!(held.arrived(&g, e, kind), None);
            }
            // Each frame, then `apply`: GTK's focus, the keys sent to the window, and the events
            // that go on to the UI
            let (mut focused, mut window, mut ui) = (true, Vec::new(), Vec::new());
            for t in [1.2, 1.3, 1.4] {
                let out = frame(&mut ctx, &mut g, t);
                if g.takes_focus(ctx.focused()) {
                    focused = true;
                }
                if g.tab_out(out.tab_out).is_some() {
                    focused = false;
                    window.extend(held.focus_left());
                }
                window.extend(held.after_frame(&g, focused));
                while let Some(e) = held.next(&g) {
                    if e == "request" {
                        g.access_request(req.clone());
                    }
                    ui.push(e);
                }
            }
            (window, ui, focused)
        };
        assert_eq!(run(AccessAction::Click, false), (vec!["a", "b"], vec!["request"], false), "a Click on the button");
        assert_eq!(run(AccessAction::Focus, true), (vec!["a"], vec!["request", "b"], true), "a Focus on the field");
    }

    /// As above, with a screen reader's Click on the button already waiting in the queue before
    /// "a" (given at once, nothing being held then), and the Focus on the field held: the Click's
    /// frame, which doesn't bring GTK's focus back, isn't the Focus's, so "b" waits for the Focus,
    /// which brings it back, and is the field's.
    #[test]
    fn keys_behind_a_screen_readers_request_wait_for_its_own_frame() {
        // (2026-12-03 review: "b" went to the window after the Click's frame, before the Focus ran)
        use fabric_ui::{AccessAction, AccessRequest};
        let mut ctx = context();
        ctx.tab_wraps = false;
        let rect = Rect::from_min_size(Vec2::ZERO, vec2(300.0, 300.0));
        let mut g = GtkInput::new();
        let mut held = HeldEvents::default();
        let mut text = String::new();
        let mut frame = |ctx: &mut Context, g: &mut GtkInput, t: f64| {
            ctx.run(g.take(t), rect, |ui: &mut Ui| {
                ui.button("Go");
                ui.text_edit(&mut text, "Name");
            })
        };
        let out = frame(&mut ctx, &mut g, 1.0);
        let field = out.access.find(fabric_ui::Role::TextInput, "Name").unwrap().id;
        let go = out.access.find(fabric_ui::Role::Button, "Go").unwrap().id;
        ctx.request_focus(field);
        frame(&mut ctx, &mut g, 1.1);
        let click = AccessRequest { target: go, action: AccessAction::Click };
        let focus = AccessRequest { target: field, action: AccessAction::Focus };
        // The Tab and the Click handled at once, the rest held behind them
        assert_eq!(held.arrived(&g, "tab", Held::KeyPress), Some("tab"));
        type_key(&mut g, 0xff09, 23, None);
        assert_eq!(held.arrived(&g, "click", Held::access(&click)), Some("click"));
        g.access_request(click);
        for (e, kind) in [("a", Held::KeyPress), ("focus", Held::access(&focus)), ("b", Held::KeyPress)] {
            assert_eq!(held.arrived(&g, e, kind), None);
        }
        let (mut focused, mut window, mut ui) = (true, Vec::new(), Vec::new());
        for t in [1.2, 1.3, 1.4, 1.5] {
            let out = frame(&mut ctx, &mut g, t);
            if g.takes_focus(ctx.focused()) {
                focused = true;
            }
            if g.tab_out(out.tab_out).is_some() {
                focused = false;
                window.extend(held.focus_left());
            }
            window.extend(held.after_frame(&g, focused));
            while let Some(e) = held.next(&g) {
                if e == "focus" {
                    g.access_request(focus.clone());
                }
                ui.push(e);
            }
        }
        assert_eq!((window, ui, focused), (vec!["a"], vec!["focus", "b"], true));
        assert_eq!(ctx.focused(), Some(field));
    }

    /// A Focus or Click held behind a Tab that left the UI, dropped for the requests held after
    /// it, never runs: the keys it kept go to the window after the next frame.
    #[test]
    fn keys_behind_a_screen_readers_request_dropped_go_to_the_window() {
        let mut g = GtkInput::new();
        let mut held = HeldEvents::default();
        type_key(&mut g, 0xff09, 23, None);
        for (e, kind) in [("a", Held::KeyPress), ("focus", Held::Access(true)), ("b", Held::KeyPress)] {
            assert_eq!(held.arrived(&g, e, kind), None);
        }
        g.take(1.0);
        assert_eq!(held.focus_left(), vec!["a"]);
        // Requests after it, until it's dropped
        for _ in 0..fabric_ui::MAX_ACCESS_REQUESTS {
            assert_eq!(held.arrived(&g, "blur", Held::Access(false)), None);
        }
        assert_eq!(held.after_frame(&g, false), vec!["b"]);
    }

    /// As above, dropped for newer Focus or Click requests, which are held still: the keys it
    /// kept go to the window all the same, not to the UI behind the next request.
    #[test]
    fn keys_behind_a_screen_readers_request_dropped_for_newer_clicks_go_to_the_window() {
        let mut g = GtkInput::new();
        let mut held = HeldEvents::default();
        type_key(&mut g, 0xff09, 23, None);
        for (e, kind) in [("a", Held::KeyPress), ("focus", Held::Access(true)), ("b", Held::KeyPress)] {
            assert_eq!(held.arrived(&g, e, kind), None);
        }
        g.take(1.0);
        assert_eq!(held.focus_left(), vec!["a"]);
        // Clicks after it, until it's dropped
        for _ in 0..fabric_ui::MAX_ACCESS_REQUESTS {
            assert_eq!(held.arrived(&g, "click", Held::Access(true)), None);
        }
        let window = held.after_frame(&g, false);
        let first = held.next(&g);
        assert_eq!((window, first), (vec!["b"], Some("click")));
    }

    /// A key held repeats faster than frames: a repeat is dropped while one of the same key with
    /// the same modifiers is held, so it stops soon after it's let go.
    #[test]
    fn a_key_repeating_faster_than_frames_has_one_repeat_held() {
        let mut g = GtkInput::new();
        let mut held = HeldEvents::default();
        // A key event `n` as `FabricArea` gives it: handled now (a press typed), or held
        let key = |g: &mut GtkInput, held: &mut HeldEvents<u32>, n: u32, keycode: u16, state: u32, down: bool| {
            let kind = held.key(if keycode == 22 { 0xff08 } else { 0xff0d }, keycode, state, down);
            let now = held.arrived(g, n, kind);
            if now.is_some() && down {
                type_key(g, 0xff08, keycode, None);
            }
            now
        };
        // Backspace, then 20 repeats before a frame: the first is handled, one repeat held
        assert_eq!(key(&mut g, &mut held, 0, 22, 0, true), Some(0));
        for n in 1..=20 {
            assert_eq!(key(&mut g, &mut held, n, 22, 0, true), None);
        }
        // Another key's press, and Backspace's repeat with Shift, are held too; then it's let go
        key(&mut g, &mut held, 100, 36, 0, true);
        key(&mut g, &mut held, 101, 22, mask::SHIFT, true);
        key(&mut g, &mut held, 102, 22, mask::SHIFT, true);
        key(&mut g, &mut held, 103, 22, mask::SHIFT, false);
        let mut handled = Vec::new();
        while g.has_events() {
            g.take(1.0);
            while let Some(n) = held.next(&g) {
                handled.push(n);
                if n != 103 {
                    type_key(&mut g, 0xff08, 22, None);
                }
            }
        }
        assert_eq!(handled, vec![1, 100, 101, 103]);
        // Pressed again after it's let go: no repeat. Nor after focus left with it down
        assert_eq!(held.key(0xff08, 22, 0, true), Held::KeyPress);
        held.keys_up();
        assert_eq!(held.key(0xff08, 22, 0, true), Held::KeyPress);
        assert!(matches!(held.key(0xff08, 22, 0, true), Held::KeyRepeat(22, _)));
    }

    /// Keys and frames held behind a key waiting are bounded as in the queue: past
    /// `MAX_HELD_KEYS` keys waiting, held and queued, a key is dropped, but not a modifier's
    /// press; past `MAX_HELD_FRAMES` frames, a key, a button pressed or Alt is, but not the
    /// rest.
    #[test]
    fn keys_and_frames_held_are_bounded_as_in_the_queue() {
        // (2026-12-03 review: keys and clicks held here had no bound, so more of them ran than
        // when given whole, and they could pile up without end)
        use fabric_ui::{MAX_HELD_FRAMES, MAX_HELD_KEYS};
        let mut g = GtkInput::new();
        type_key(&mut g, b'a' as u32, 38, Some('a'));
        let mut held = HeldEvents::default();
        let arrive = |held: &mut HeldEvents<u32>, keyval: u32, keycode: u16| {
            let kind = held.key(keyval, keycode, 0, true);
            held.arrived(&g, keyval, kind);
            held.key(keyval, keycode, 0, false);
        };
        for _ in 0..MAX_HELD_KEYS + 5 {
            arrive(&mut held, b'b' as u32, 56);
            arrive(&mut held, 0xffe1, 50);
        }
        let count = |held: &HeldEvents<u32>, keyval: u32| held.held.iter().filter(|e| e.0 == keyval).count();
        assert_eq!((count(&held, b'b' as u32), count(&held, 0xffe1)), (MAX_HELD_KEYS - 1, MAX_HELD_KEYS + 5), "keys, and Shift's presses");
        for _ in 0..MAX_HELD_FRAMES {
            for (e, kind) in [(1, Held::Press), (2, Held::Other), (3, Held::Alt), (4, Held::Other)] {
                held.arrived(&g, e, kind);
            }
        }
        let frames = held.held.iter().filter(|e| e.1.starts_frame()).count();
        assert_eq!(frames, MAX_HELD_FRAMES - 1, "with the key queued");
        assert_eq!((count(&held, 2), count(&held, 4)), (MAX_HELD_FRAMES, MAX_HELD_FRAMES));
    }

    #[test]
    fn keys_down_when_a_grab_takes_the_keyboard_are_let_go() {
        let mut held = HeldEvents::<u32>::default();
        let repeats = |held: &mut HeldEvents<u32>| matches!(held.key(0xff0d, 36, 0, true), Held::KeyRepeat(..));
        // Enter pressed, and the app opens a menu (a GTK grab) on it: Enter's release goes there
        assert_eq!(held.key(0xff0d, 36, 0, true), Held::KeyPress);
        held.grab_notify(false);
        assert!(repeats(&mut held), "a grab ending lets nothing go");
        held.grab_notify(true);
        assert_eq!(held.key(0xff0d, 36, 0, true), Held::KeyPress, "pressed again once shadowed: no repeat");
        // A keyboard grab broken lets keys go; a pointer grab doesn't
        held.grab_broken(false);
        assert!(repeats(&mut held));
        held.grab_broken(true);
        assert_eq!(held.key(0xff0d, 36, 0, true), Held::KeyPress);
        // Enter held repeating behind a key waiting, then a menu opened on it: Enter pressed
        // again is a press, kept, not a repeat dropped
        let g = GtkInput::new();
        let mut held = HeldEvents::<u32>::default();
        held.held.push_back((0, Held::KeyPress));
        held.key(0xff0d, 36, 0, true);
        let repeat = held.key(0xff0d, 36, 0, true);
        assert_eq!(held.arrived(&g, 1, repeat), None);
        held.grab_notify(true);
        let again = held.key(0xff0d, 36, 0, true);
        assert_eq!(held.arrived(&g, 2, again), None);
        assert_eq!(held.held.iter().map(|&(e, _)| e).collect::<Vec<_>>(), [0, 1, 2]);
    }

    #[test]
    fn the_pointer_is_in_the_widgets_points() {
        let mut g = GtkInput::new();
        g.pointer_moved(12.5, 40.0);
        assert_eq!(g.take(1.0).pointer, Some(vec2(12.5, 40.0)));
        g.pointer_left();
        assert_eq!(g.take(1.1).pointer, None);
    }

    #[test]
    fn the_pointer_stays_where_it_is_in_the_window_when_the_widget_moves() {
        let mut g = GtkInput::new();
        g.pointer_moved(30.0, 40.0);
        g.take(1.0);
        // The widget moved 20 points left (grown by its left edge): the pointer is 20 further in
        g.widget_moved(-20.0, 0.0);
        assert_eq!(g.take(1.1).pointer, Some(vec2(50.0, 40.0)));
        // Outside the widget, it stays outside
        g.pointer_left();
        g.widget_moved(5.0, 5.0);
        assert_eq!(g.take(1.2).pointer, None);
    }

    #[test]
    fn a_press_and_release_last_one_frame_each() {
        let mut g = GtkInput::new();
        assert!(g.button(1, true));
        let pressed = g.take(1.0).primary;
        assert!(pressed.pressed && pressed.down);
        assert!(g.touched(), "held");
        let held = g.take(1.1).primary;
        assert!(held.down && !held.pressed);
        g.button(1, false);
        let released = g.take(1.2).primary;
        assert!(released.released && !released.down);
        assert!(g.button(3, true) && g.take(1.3).secondary.pressed, "the right button is the secondary");
        assert!(!g.button(2, true), "the middle button isn't used");
    }

    #[test]
    fn a_click_between_frames_is_seen_whole() {
        let mut g = GtkInput::new();
        g.button(1, true);
        g.button(1, false);
        let b = g.take(1.0).primary;
        assert!(b.pressed && b.released && !b.down);
    }

    #[test]
    fn scrolling_adds_up_until_the_frame() {
        let mut g = GtkInput::new();
        g.scroll(Scroll::Down);
        g.scroll(Scroll::Smooth { dx: 0.0, dy: 0.5 });
        assert_eq!(g.take(1.0).wheel, vec2(0.0, -60.0));
        assert_eq!(g.take(1.1).wheel, vec2(0.0, 0.0));
    }

    #[test]
    fn a_typed_key_gives_its_key_and_its_text() {
        let mut g = GtkInput::new();
        let mark = g.key_pressed(b'a' as u32, 38, 0);
        g.key_filtered(mark, false, Some('a'));
        assert_eq!(g.take(1.0).events, vec![InputEvent::Key(Key::A), InputEvent::Text("a".into())]);
        // Through GTK's simple input method, the text comes as a commit
        let mark = g.key_pressed(b'b' as u32, 56, 0);
        g.commit("b");
        g.key_filtered(mark, true, Some('b'));
        assert_eq!(g.take(1.1).events, vec![InputEvent::Key(Key::B), InputEvent::Text("b".into())]);
    }

    #[test]
    fn a_shortcut_types_nothing_and_releasing_ctrl_ends_it() {
        let mut g = GtkInput::new();
        g.key_pressed(0xffe3, 37, 0);
        let mark = g.key_pressed(b's' as u32, 39, mask::CONTROL);
        g.key_filtered(mark, false, Some('s'));
        let i = g.take(1.0);
        assert!(i.modifiers.command);
        assert_eq!(i.events, vec![InputEvent::Key(Key::S)]);
        g.key_released(0xffe3, mask::CONTROL);
        assert!(!g.take(1.1).modifiers.command);
        // Tab's character is a control one: never typed
        let mark = g.key_pressed(0xff09, 23, 0);
        g.key_filtered(mark, false, Some('\t'));
        assert_eq!(g.take(1.2).events, vec![InputEvent::Key(Key::Tab)]);
    }

    #[test]
    fn composing_takes_the_keys_and_ends_in_a_commit() {
        let mut g = GtkInput::new();
        g.ime_changed(ImeChange::On);
        // n begins composing: its key is the input method's
        let mark = g.key_pressed(b'n' as u32, 57, 0);
        g.preedit("n", 1);
        g.key_filtered(mark, true, Some('n'));
        let mark = g.key_pressed(b'i' as u32, 31, 0);
        g.preedit("ni", 2);
        g.key_filtered(mark, true, Some('i'));
        assert_eq!(g.take(1.0).events, vec![
            InputEvent::Ime(Ime::Enabled),
            InputEvent::Ime(Ime::Preedit { text: "n".into(), cursor: Some((1, 1)) }),
            InputEvent::Ime(Ime::Preedit { text: "ni".into(), cursor: Some((2, 2)) }),
        ]);
        // Space picks 你: no Space key for the UI
        let mark = g.key_pressed(b' ' as u32, 65, 0);
        g.commit("你");
        g.preedit("", 0);
        g.key_filtered(mark, true, Some(' '));
        // (The commit ended composing, so the input method's empty preedit after it says nothing new)
        assert_eq!(g.take(1.1).events, vec![InputEvent::Ime(Ime::Commit("你".into()))]);
        // Composing is over: keys are the UI's again
        let mark = g.key_pressed(0xff51, 113, 0);
        g.key_filtered(mark, false, None);
        assert_eq!(g.take(1.2).events, vec![InputEvent::Key(Key::Left)]);
    }

    #[test]
    fn keys_after_a_tab_wait_for_the_next_frame() {
        let mut g = GtkInput::new();
        for (keyval, keycode, c) in [(b'a' as u32, 38, Some('a')), (0xff09, 23, None), (b'n' as u32, 57, Some('n'))] {
            let mark = g.key_pressed(keyval, keycode, 0);
            g.key_filtered(mark, false, c);
        }
        assert_eq!(g.take(1.0).events, vec![InputEvent::Key(Key::A), InputEvent::Text("a".into())]);
        assert!(g.touched() && g.has_events(), "another frame is wanted");
        assert_eq!(g.take(1.1).events, vec![InputEvent::Key(Key::Tab)], "a key a frame");
        assert_eq!(g.take(1.2).events, vec![InputEvent::Key(Key::N), InputEvent::Text("n".into())]);
        assert!(!g.has_events());
    }

    #[test]
    fn a_shortcut_let_go_before_the_frame_still_has_its_modifiers() {
        let mut g = GtkInput::new();
        let mark = g.key_pressed(b'a' as u32, 38, 0);
        g.key_filtered(mark, false, Some('a'));
        // Ctrl+C pressed and let go before the next frame
        g.key_pressed(0xffe3, 37, 0);
        let mark = g.key_pressed(b'c' as u32, 54, mask::CONTROL);
        g.key_filtered(mark, false, Some('c'));
        g.key_released(b'c' as u32, mask::CONTROL);
        g.key_released(0xffe3, mask::CONTROL);
        let first = g.take(1.0);
        assert_eq!((first.events, first.modifiers.command), (vec![InputEvent::Key(Key::A), InputEvent::Text("a".into())], false));
        let second = g.take(1.1);
        assert_eq!((second.events, second.modifiers.command), (vec![InputEvent::Key(Key::C)], true), "a frame of its own, with Ctrl");
        assert!(!g.take(1.2).modifiers.command, "and Ctrl is up after");
    }

    #[test]
    fn a_click_after_a_shortcut_has_the_modifiers_held_when_clicked() {
        let mut g = GtkInput::new();
        // Ctrl+C, Ctrl let go, then a plain click, all before the next frame
        g.key_pressed(0xffe3, 37, 0);
        let mark = g.key_pressed(b'c' as u32, 54, mask::CONTROL);
        g.key_filtered(mark, false, Some('c'));
        g.key_released(0xffe3, mask::CONTROL);
        g.button(1, true);
        g.button(1, false);
        let first = g.take(1.0);
        assert_eq!((first.events, first.modifiers.command, first.primary.pressed), (vec![InputEvent::Key(Key::C)], true, false));
        let second = g.take(1.1);
        assert!(second.primary.pressed && second.primary.released, "the click, in a frame of its own");
        assert!(!second.modifiers.command, "not a Ctrl+click");
        // Ctrl held for a click and scrolling, and let go before the frame: they keep it
        g.set_modifiers(mask::CONTROL);
        g.button(1, true);
        g.scroll(Scroll::Up);
        g.set_modifiers(0);
        let held = g.take(1.2);
        assert!(held.primary.pressed && held.modifiers.command, "a Ctrl+click");
        let wheel = g.take(1.3);
        assert!(wheel.modifiers.command && wheel.wheel == vec2(0.0, 40.0), "and Ctrl+wheel, after the press has run");
        assert!(!g.take(1.4).modifiers.command);
    }

    #[test]
    fn shortcuts_reach_the_ui_while_composing() {
        let mut g = GtkInput::new();
        g.ime_changed(ImeChange::On);
        let mark = g.key_pressed(b'k' as u32, 45, 0);
        g.preedit("k", 1);
        g.key_filtered(mark, true, Some('k'));
        g.take(1.0);
        // Ctrl+S never goes to the input method
        g.key_pressed(0xffe3, 37, 0);
        let mark = g.key_pressed(b's' as u32, 39, mask::CONTROL);
        g.key_filtered(mark, false, Some('s'));
        let i = g.take(1.1);
        assert_eq!((i.events, i.modifiers.command), (vec![InputEvent::Key(Key::S)], true));
        g.key_released(0xffe3, mask::CONTROL);
        // A key the input method lets by while composing is the UI's; one it takes isn't
        let mark = g.key_pressed(0xff1b, 9, 0);
        g.key_filtered(mark, false, None);
        let mark = g.key_pressed(0xff08, 22, 0);
        g.key_filtered(mark, true, None);
        assert_eq!(g.take(1.2).events, vec![InputEvent::Key(Key::Escape)]);
    }

    /// Ctrl+V pressed and let go.
    fn ctrl_v(g: &mut GtkInput) {
        g.key_pressed(0xffe3, 37, 0);
        let mark = g.key_pressed(b'v' as u32, 55, mask::CONTROL);
        g.key_filtered(mark, false, Some('v'));
        g.key_released(0xffe3, mask::CONTROL);
    }

    fn type_key(g: &mut GtkInput, keyval: u32, keycode: u16, c: Option<char>) {
        let mark = g.key_pressed(keyval, keycode, 0);
        g.key_filtered(mark, false, c);
    }

    #[test]
    fn pasted_text_goes_only_to_the_field_that_asked() {
        let (a, b) = (Some(Id::new("a")), Some(Id::new("b")));
        let mut g = GtkInput::new();
        ctrl_v(&mut g);
        g.take(1.0);
        let id = g.wants_paste().unwrap();
        assert!(g.paste_reply(id, a, b, Some("x".into())), "focus moved on before the text came: input goes on");
        assert!(g.take(1.1).events.is_empty(), "with nothing pasted");
        ctrl_v(&mut g);
        g.take(1.2);
        let id = g.wants_paste().unwrap();
        assert!(g.paste_reply(id, None, None, Some("x".into())));
        assert!(g.take(1.3).events.is_empty(), "nothing focused to paste into");
        ctrl_v(&mut g);
        g.take(1.4);
        let id = g.wants_paste().unwrap();
        assert!(g.paste_reply(id, a, a, Some("y".into())));
        assert_eq!(g.take(1.5).events, vec![InputEvent::Paste("y".into())]);
    }

    #[test]
    fn a_click_hits_where_the_pointer_was_when_clicked() {
        let mut g = GtkInput::new();
        // Clicked at A, then moved to B, before the next frame
        g.pointer_moved(10.0, 10.0);
        g.button(1, true);
        g.button(1, false);
        g.pointer_moved(200.0, 50.0);
        let click = g.take(1.0);
        assert!(click.primary.pressed && click.primary.released);
        assert_eq!(click.pointer, Some(vec2(10.0, 10.0)), "on A");
        assert_eq!(g.take(1.1).pointer, Some(vec2(200.0, 50.0)), "then at B");
        // Pressed at A and let go at B: each where it happened, a frame each
        g.pointer_moved(10.0, 10.0);
        g.button(1, true);
        g.pointer_moved(200.0, 50.0);
        g.button(1, false);
        let down = g.take(1.2);
        assert!(down.primary.pressed && !down.primary.released && down.pointer == Some(vec2(10.0, 10.0)));
        let up = g.take(1.3);
        assert!(up.primary.released && up.pointer == Some(vec2(200.0, 50.0)));
        // Clicked, then the pointer left the widget
        g.button(1, true);
        g.button(1, false);
        g.pointer_left();
        assert_eq!(g.take(1.4).pointer, Some(vec2(200.0, 50.0)), "the click still has its place");
        assert_eq!(g.take(1.5).pointer, None);
    }

    #[test]
    fn the_clipboard_is_asked_for_once_the_paste_shortcuts_frame_has_run() {
        let mut g = GtkInput::new();
        // Tab then Ctrl+V before the next frame: the paste is for the field Tab moves to
        type_key(&mut g, 0xff09, 23, None);
        ctrl_v(&mut g);
        assert_eq!(g.take(1.0).events, vec![InputEvent::Key(Key::Tab)]);
        assert!(g.wants_paste().is_none(), "focus hasn't moved yet");
        assert_eq!(g.take(1.1).events, vec![InputEvent::Key(Key::V)]);
        let id = g.wants_paste().expect("asked for after the frame Tab moved focus in");
        assert!(!g.has_events());
        let a = Some(Id::new("a"));
        assert!(g.paste_reply(id, a, a, Some("x".into())));
        assert_eq!(g.take(1.2).events, vec![InputEvent::Paste("x".into())]);
        // Ctrl+V then Tab: the Tab waits, so the paste is for the field Ctrl+V was pressed in
        ctrl_v(&mut g);
        type_key(&mut g, 0xff09, 23, None);
        assert_eq!(g.take(1.3).events, vec![InputEvent::Key(Key::V)]);
        let id = g.wants_paste().unwrap();
        // Its text comes while the Tab still waits: pasted before it, into the field that asked
        assert!(g.paste_reply(id, a, a, Some("x".into())));
        assert_eq!(g.take(1.4).events, vec![InputEvent::Paste("x".into())]);
        assert!(g.wants_paste().is_none());
        assert_eq!(g.take(1.5).events, vec![InputEvent::Key(Key::Tab)]);
    }

    #[test]
    fn typing_after_ctrl_v_waits_for_the_clipboard() {
        let a = Some(Id::new("a"));
        let mut g = GtkInput::new();
        // Ctrl+V, then x typed into the field before the clipboard answers
        ctrl_v(&mut g);
        assert_eq!(g.take(1.0).events, vec![InputEvent::Key(Key::V)]);
        let id = g.wants_paste().unwrap();
        type_key(&mut g, b'x' as u32, 53, Some('x'));
        assert!(!g.has_events(), "x waits for the paste");
        assert!(g.take(1.1).events.is_empty());
        assert!(g.paste_reply(id, a, a, Some("pasted".into())));
        assert_eq!(g.take(1.2).events, vec![InputEvent::Paste("pasted".into())]);
        assert_eq!(g.take(1.3).events, vec![InputEvent::Key(Key::X), InputEvent::Text("x".into())], "pasted, then x");
        // A clipboard that doesn't answer in time is given up: x goes on, and its late text is dropped
        ctrl_v(&mut g);
        g.take(1.4);
        let id = g.wants_paste().unwrap();
        type_key(&mut g, b'x' as u32, 53, Some('x'));
        assert!(g.paste_reply(id, a, a, None));
        assert_eq!(g.take(1.5).events, vec![InputEvent::Key(Key::X), InputEvent::Text("x".into())]);
        assert!(!g.paste_reply(id, a, a, Some("late".into())));
        assert!(!g.has_events());
    }

    #[test]
    fn typing_before_a_click_runs_before_it_moves_focus() {
        let mut g = GtkInput::new();
        // "a", a click on another field, then "b", all before the next frame
        type_key(&mut g, b'a' as u32, 38, Some('a'));
        g.button(1, true);
        g.button(1, false);
        type_key(&mut g, b'b' as u32, 56, Some('b'));
        let typed = g.take(1.0);
        assert_eq!(typed.events, vec![InputEvent::Key(Key::A), InputEvent::Text("a".into())]);
        assert!(!typed.primary.pressed, "into the field focused before the click");
        let clicked = g.take(1.1);
        assert!(clicked.primary.pressed && clicked.primary.released && clicked.events.is_empty());
        assert_eq!(g.take(1.2).events, vec![InputEvent::Key(Key::B), InputEvent::Text("b".into())], "then into the field clicked");
    }

    #[test]
    fn a_double_click_before_a_frame_is_two_clicks() {
        let mut g = GtkInput::new();
        for _ in 0..2 {
            g.button(1, true);
            g.button(1, false);
        }
        for t in [1.0, 1.1] {
            let b = g.take(t).primary;
            assert!(b.pressed && b.released, "a click a frame");
        }
        assert!(!g.has_events());
    }

    #[test]
    fn keys_after_a_focus_change_wait_for_the_input_method_of_the_field_it_focuses() {
        let mut g = GtkInput::new();
        let mut held = HeldEvents::default();
        // Before anything that moves focus, keys go to the input method at once
        assert_eq!(held.arrived(&g, "a", Held::KeyPress), Some("a"));
        type_key(&mut g, b'a' as u32, 38, Some('a'));
        g.take(0.9);
        // Tab, then a key the field Tab focuses composes with, then a click
        assert_eq!(held.arrived(&g, "tab", Held::KeyPress), Some("tab"));
        type_key(&mut g, 0xff09, 23, None);
        assert_eq!(held.arrived(&g, "n", Held::KeyPress), None, "for the field focused next");
        assert_eq!(held.arrived(&g, "click", Held::Press), None, "and what follows waits behind it");
        assert_eq!(held.next(&g), None, "until Tab's frame has run");
        g.take(1.0);
        g.take(1.1);
        assert_eq!(held.next(&g), Some("n"));
        assert_eq!(held.next(&g), Some("click"));
        assert_eq!(held.next(&g), None, "nothing more held");
        // A key after a click waits for the click too, but a click held before it doesn't wait
        g.button(1, true);
        assert_eq!(held.arrived(&g, "x", Held::KeyPress), None);
        assert_eq!(held.arrived(&g, "release", Held::Other), None);
        g.take(1.2);
        assert_eq!((held.next(&g), held.next(&g)), (Some("x"), Some("release")));
        assert_eq!(held.arrived(&g, "y", Held::KeyPress), Some("y"), "nothing waits now");
    }

    #[test]
    fn keys_held_behind_a_tab_that_leaves_the_ui_go_to_the_window() {
        let mut g = GtkInput::new();
        let mut held = HeldEvents::default();
        // The UI's last widget focused: Tab, then "x" typed, the pointer moved, and "y", before
        // Tab's frame has run
        assert_eq!(held.arrived(&g, "tab", Held::KeyPress), Some("tab"));
        type_key(&mut g, 0xff09, 23, None);
        assert_eq!(held.arrived(&g, "x", Held::KeyPress), None);
        assert_eq!(held.arrived(&g, "x up", Held::KeyRelease), None);
        assert_eq!(held.arrived(&g, "moved", Held::Other), None);
        assert_eq!(held.arrived(&g, "y", Held::KeyPress), None);
        g.take(1.0);
        // Tab left the UI, and GTK focused the entry after it: the keys are the entry's
        assert_eq!(held.focus_left(), vec!["x", "x up", "y"]);
        assert_eq!(held.next(&g), Some("moved"), "the pointer is still this widget's");
        assert_eq!(held.next(&g), None);
        // Keys after a click back in the widget are its own
        type_key(&mut g, 0xff09, 23, None);
        for (e, kind) in [("a", Held::KeyPress), ("click", Held::Press), ("b", Held::KeyPress)] {
            assert_eq!(held.arrived(&g, e, kind), None);
        }
        g.take(1.1);
        assert_eq!(held.focus_left(), vec!["a"]);
        assert_eq!((held.next(&g), held.next(&g), held.next(&g)), (Some("click"), Some("b"), None));
    }

    /// The input method's signals and a screen reader's requests are held in order behind the
    /// keys held before them, but a signal while a key is handed to the input method is that
    /// key's own (its text, in its frame), and one during the reset is the reset's: both are
    /// given now. Requests held are bounded, the oldest going, and a Focus or Click held behind
    /// a Tab that left the UI keeps the keys after it, as a click does.
    #[test]
    fn the_input_methods_signals_and_screen_reader_requests_wait_behind_keys_held() {
        // (2026-12-03 review: they went straight into the queue, ahead of keys held before them)
        use fabric_ui::{AccessAction, AccessRequest, MAX_ACCESS_REQUESTS};
        let mut g = GtkInput::new();
        let mut held = HeldEvents::default();
        type_key(&mut g, 0xff09, 23, None);
        assert_eq!(held.arrived(&g, "x", Held::KeyPress), None);
        assert_eq!(held.ime(&g, "commit before x"), None, "an asynchronous input method's, behind x");
        assert_eq!(held.arrived(&g, "click", Held::access(&AccessRequest { target: Id::new("b"), action: AccessAction::Click })), None);
        assert_eq!(g.take(1.0).events, vec![InputEvent::Key(Key::Tab)]);
        assert_eq!(held.next(&g), Some("x"));
        let mark = g.key_pressed(b'x' as u32, 53, 0);
        assert_eq!(held.ime(&g, "x's commit"), Some("x's commit"), "the key's own, now");
        g.commit("x");
        g.key_filtered(mark, true, Some('x'));
        assert_eq!(g.take(1.1).events, vec![InputEvent::Key(Key::X), InputEvent::Text("x".into())]);
        assert_eq!((held.next(&g), held.next(&g), held.next(&g)), (Some("commit before x"), Some("click"), None));
        // The reset's, with keys held
        type_key(&mut g, 0xff09, 23, None);
        assert_eq!(held.arrived(&g, "y", Held::KeyPress), None);
        g.ime_resetting(true);
        assert_eq!(held.ime(&g, "the reset's"), Some("the reset's"));
        g.ime_resetting(false);
        assert_eq!(held.ime(&g, "late"), None);
        g.take(1.2);
        assert_eq!((held.next(&g), held.next(&g)), (Some("y"), Some("late")));

        // At most `MAX_ACCESS_REQUESTS` held: the newest
        let mut held = HeldEvents::default();
        type_key(&mut g, 0xff09, 23, None);
        held.arrived(&g, 0, Held::KeyPress);
        for n in 1..=MAX_ACCESS_REQUESTS + 5 {
            assert_eq!(held.arrived(&g, n, Held::Access(false)), None);
        }
        g.take(1.3);
        let left: Vec<_> = std::iter::from_fn(|| held.next(&g)).collect();
        assert_eq!(left, [0].into_iter().chain(6..=MAX_ACCESS_REQUESTS + 5).collect::<Vec<_>>());

        // A Tab that left the UI: keys before a Focus or Click go to the window, those after
        // stay; other requests stay, and keep no keys
        let mut held = HeldEvents::default();
        type_key(&mut g, 0xff09, 23, None);
        for (e, kind) in [("a", Held::KeyPress), ("blur", Held::Access(false)), ("b", Held::KeyPress), ("focus", Held::Access(true)), ("c", Held::KeyPress)] {
            assert_eq!(held.arrived(&g, e, kind), None);
        }
        g.take(1.4);
        assert_eq!(held.focus_left(), vec!["a", "b"]);
        assert_eq!(std::iter::from_fn(|| held.next(&g)).collect::<Vec<_>>(), ["blur", "focus", "c"]);
    }

    #[test]
    fn losing_focus_forgets_modifiers_and_stops_composing() {
        let mut g = GtkInput::new();
        g.set_modifiers(mask::SHIFT | mask::CONTROL);
        g.preedit("ka", 2);
        g.take(1.0);
        g.focus_lost();
        let i = g.take(1.1);
        assert_eq!(i.modifiers, Default::default());
        assert_eq!(i.events, vec![InputEvent::Ime(Ime::Preedit { text: String::new(), cursor: None })]);
        g.focus_lost();
        assert!(g.take(1.2).events.is_empty(), "nothing to stop the second time");
    }

    #[test]
    fn being_used_is_any_input_since_the_last_frame() {
        let mut g = GtkInput::new();
        assert!(!g.touched());
        g.paste("x".into());
        assert!(g.touched());
        assert_eq!(g.take(1.0).events, vec![InputEvent::Paste("x".into())]);
        assert!(!g.touched());
    }

    #[test]
    fn alt_held_as_focus_leaves_or_comes_back_is_no_tap() {
        let alt = 0xffe9;
        let mut g = GtkInput::new();
        // Alt pressed here, then Alt+Tab to another window, whose release goes there
        g.key_pressed(alt, 64, 0);
        g.focus_lost();
        g.take(1.0);
        // Back: the pointer moves and is clicked with nothing held
        g.pointer_moved(5.0, 5.0);
        g.set_modifiers(0);
        g.button(1, true);
        assert!(!g.take(1.1).events.contains(&InputEvent::AltTapped));
        g.button(1, false);
        g.take(1.2);
        // Back with Alt+Tab, Alt still held (its press was the other window's), let go here
        g.set_modifiers(mask::MOD1);
        g.key_released(alt, mask::MOD1);
        assert!(g.take(1.3).events.is_empty(), "no tap");
        // Alt pressed here, Alt+Tab away and straight back, and let go here
        g.key_pressed(alt, 64, 0);
        g.focus_lost();
        g.key_released(alt, mask::MOD1);
        assert!(g.take(1.4).events.is_empty(), "no tap either");
    }

    #[test]
    fn text_typed_with_alt_is_a_shortcut() {
        let alt = 0xffe9;
        let mut g = GtkInput::new();
        // Alt+V, no text field focused: GDK's keyval is still v, and its character 'v'
        g.key_pressed(alt, 64, 0);
        let mark = g.key_pressed(b'v' as u32, 55, mask::MOD1);
        g.key_filtered(mark, false, Some('v'));
        g.key_released(alt, mask::MOD1);
        assert_eq!(g.take(1.0).events, vec![InputEvent::Key(Key::V)], "a shortcut, typing nothing");
        // Alt+М on a Russian layout is the key in V's place
        g.key_pressed(alt, 64, 0);
        let mark = g.key_pressed(0x6cd, 55, mask::MOD1);
        g.key_filtered(mark, false, Some('м'));
        assert_eq!(g.take(1.1).events, vec![InputEvent::Key(Key::V)]);
    }

    /// What GDK gives `FabricArea` with an asynchronous input method (IBus), for
    /// `AsyncArea`.
    #[derive(Copy, Clone, Debug)]
    enum Async {
        /// A key pressed (keyval, which is its character, and hardware keycode), or let go.
        Key(char, u16),
        Up(char, u16),
        /// The key the input method took, put back (it wants nothing of it).
        Back(char, u16),
        /// The primary button pressed or let go, there.
        Button(Vec2, bool),
    }

    /// Two text fields, A and B, fed as `FabricArea` feeds them (`HeldEvents`, then
    /// `GtkInput`), with an input method that takes every key while a field is focused and puts
    /// it back on a later turn of the main loop (`answer`), as IBus does.
    struct AsyncArea {
        ctx: Context,
        g: GtkInput,
        held: HeldEvents<Async>,
        ime: fabric_ui::ImeFocus,
        texts: (String, String),
        /// The keys the input method has yet to put back.
        owed: VecDeque<Async>,
        places: (Vec2, Vec2),
    }

    impl AsyncArea {
        fn new() -> AsyncArea {
            let mut a = AsyncArea { ctx: context(), g: GtkInput::new(), held: HeldEvents::default(), ime: fabric_ui::ImeFocus::default(), texts: Default::default(), owed: VecDeque::new(), places: (Vec2::ZERO, Vec2::ZERO) };
            let out = a.frame();
            let at = |label: &str| out.access.find(fabric_ui::Role::TextInput, label).unwrap().rect.center();
            a.places = (at("A"), at("B"));
            a
        }

        /// `area.rs`'s `connect_*` handlers, `held_key` and `input_event`.
        fn arrive(&mut self, e: Async) {
            let kind = match e {
                Async::Key(c, code) | Async::Back(c, code) => self.g.put_back(code, self.held.key(c as u32, code, 0, true)),
                Async::Up(c, code) => self.held.key(c as u32, code, 0, false),
                Async::Button(_, true) => Held::Press,
                Async::Button(_, false) => Held::Other,
            };
            let owed = self.g.ime_owes();
            if let Some(e) = self.held.arrived(&self.g, e, kind) {
                self.handle(e);
                if owed && !self.g.ime_owes() {
                    self.release();
                }
            }
        }

        /// `area.rs`'s `handle`: a key goes to the input method while a field has focus, which
        /// takes it (a key put back has the mark it lets by).
        fn handle(&mut self, e: Async) {
            match e {
                Async::Key(c, code) if self.ime.is_on() => {
                    let mark = self.g.key_pressed(c as u32, code, 0);
                    self.g.key_filtered(mark, true, Some(c));
                    self.owed.push_back(Async::Back(c, code));
                }
                Async::Key(c, code) | Async::Back(c, code) => {
                    let mark = self.g.key_pressed(c as u32, code, 0);
                    self.g.key_filtered(mark, false, Some(c));
                }
                Async::Up(c, _) => self.g.key_released(c as u32, 0),
                Async::Button(p, down) => {
                    self.g.pointer_moved(p.x as f64, p.y as f64);
                    self.g.button(1, down);
                }
            }
        }

        /// `release_held`.
        fn release(&mut self) {
            while let Some(e) = self.held.next(&self.g) {
                self.handle(e);
            }
        }

        /// The input method puts back the oldest key it took.
        fn answer(&mut self) {
            let e = self.owed.pop_front().expect("a key owed");
            self.arrive(e);
        }

        /// A frame, then the events held go on (`apply`).
        fn frame(&mut self) -> fabric_ui::FrameOutput {
            let rect = Rect::from_min_size(Vec2::ZERO, vec2(300.0, 300.0));
            let texts = &mut self.texts;
            let out = self.ctx.run(self.g.take(1.0), rect, |ui: &mut Ui| {
                ui.text_edit(&mut texts.0, "A");
                ui.text_edit(&mut texts.1, "B");
            });
            self.g.ime_changed(self.ime.frame(out.ime.is_some(), self.ctx.focused()));
            self.release();
            out
        }

        fn click(&mut self, p: Vec2) {
            self.arrive(Async::Button(p, true));
            self.arrive(Async::Button(p, false));
        }

        /// The input method's answers, then a frame, until nothing waits.
        fn settle(&mut self) {
            for _ in 0..20 {
                while !self.owed.is_empty() {
                    self.answer();
                }
                self.frame();
            }
            assert!(!self.g.has_events() && self.owed.is_empty());
        }
    }

    /// A field focused, then a and b typed and the other field clicked, all before the next
    /// frame, with an asynchronous input method (IBus) that puts back each key it takes on a
    /// later turn of the main loop: the keys are typed into the field they were typed in, never
    /// the one clicked after them (2026-12-03 review: the click went ahead of the keys put back,
    /// held behind it, and moved focus before them).
    #[test]
    fn keys_an_asynchronous_input_method_puts_back_are_typed_before_a_click_after_them() {
        let (a, b) = (('a', 38), ('b', 56));
        // The input method puts each key back before the next comes; b, held behind a until a's
        // frame has run, is handed to it after that frame, with the click held behind it
        let mut t = AsyncArea::new();
        let (field_a, field_b) = t.places;
        t.click(field_a);
        t.settle();
        t.arrive(Async::Key(a.0, a.1));
        t.answer();
        t.arrive(Async::Up(a.0, a.1));
        t.arrive(Async::Key(b.0, b.1));
        t.arrive(Async::Up(b.0, b.1));
        t.click(field_b);
        // (b goes to the input method after a's frame, and the click waits for it)
        t.frame();
        t.settle();
        assert_eq!(t.texts, ("ab".to_string(), String::new()), "put back after a's frame");
        // It puts both back only after the click: they wait for it, and so does the click
        let mut t = AsyncArea::new();
        t.click(field_a);
        t.settle();
        t.arrive(Async::Key(a.0, a.1));
        t.arrive(Async::Up(a.0, a.1));
        t.arrive(Async::Key(b.0, b.1));
        t.arrive(Async::Up(b.0, b.1));
        t.click(field_b);
        t.answer();
        t.settle();
        assert_eq!(t.texts, ("ab".to_string(), String::new()), "put back after the click");
        // A key it swallows holds what came after it only until the next frame
        let mut t = AsyncArea::new();
        t.click(field_a);
        t.settle();
        t.arrive(Async::Key(a.0, a.1));
        t.owed.clear();
        t.click(field_b);
        assert!(t.g.ime_owes());
        t.frame();
        assert!(!t.g.ime_owes(), "given up at the frame");
        t.settle();
        let field_b_id = t.frame().access.find(fabric_ui::Role::TextInput, "B").map(|n| n.id);
        assert_eq!(t.ctx.focused(), field_b_id, "the click went on");
    }

    #[test]
    fn a_key_an_asynchronous_input_method_puts_back_reaches_the_ui_once() {
        let mut g = GtkInput::new();
        g.ime_changed(ImeChange::On);
        g.take(1.0);
        // IBus (asynchronous) takes Backspace, wants nothing of it, and puts it back as a new event
        let mark = g.key_pressed(0xff08, 22, 0);
        g.key_filtered(mark, true, None);
        assert!(g.take(1.1).events.is_empty(), "not yet");
        let mark = g.key_pressed(0xff08, 22, 0);
        g.key_filtered(mark, false, None);
        assert_eq!(g.take(1.2).events, vec![InputEvent::Key(Key::Backspace)], "once");
        // The same for a letter it lets by
        let mark = g.key_pressed(b'a' as u32, 38, 0);
        g.key_filtered(mark, true, Some('a'));
        let mark = g.key_pressed(b'a' as u32, 38, 0);
        g.key_filtered(mark, false, Some('a'));
        assert_eq!(g.take(1.3).events, vec![InputEvent::Key(Key::A), InputEvent::Text("a".into())]);
        // One it composes with: its preedit, then its commit, come later, and the key never
        let mark = g.key_pressed(b'n' as u32, 57, 0);
        g.key_filtered(mark, true, Some('n'));
        g.preedit("n", 1);
        let mark = g.key_pressed(b' ' as u32, 65, 0);
        g.key_filtered(mark, true, Some(' '));
        g.commit("你");
        g.preedit("", 0);
        assert_eq!(g.take(1.4).events, vec![
            InputEvent::Ime(Ime::Preedit { text: "n".into(), cursor: Some((1, 1)) }),
            InputEvent::Ime(Ime::Commit("你".into())),
        ]);
    }

    #[test]
    fn screen_reader_requests_while_no_frame_runs_are_capped() {
        let req = |n: usize| fabric_ui::AccessRequest { target: Id::new(n), action: fabric_ui::AccessAction::Focus };
        let mut g = GtkInput::new();
        for n in 0..1000 {
            g.access_request(req(n));
        }
        let mut events = Vec::new();
        while g.has_events() {
            events.extend(g.take(1.0).events);
        }
        assert!(events.len() < 100, "{} waiting", events.len());
        assert_eq!(events.last(), Some(&InputEvent::Access(req(999))), "the newest kept");
    }

    /// "x" typed into A, then a screen reader moves focus to B before a frame (Focus moves it as
    /// the frame begins): the x is A's, and a key pressed after the request waits for it, for
    /// the input method of the field it's for.
    #[test]
    fn a_screen_readers_request_has_a_frame_of_its_own_and_holds_keys_behind_it() {
        let req = fabric_ui::AccessRequest { target: Id::new("b"), action: fabric_ui::AccessAction::Focus };
        let mut g = GtkInput::new();
        type_key(&mut g, b'x' as u32, 53, Some('x'));
        g.commit("你");
        g.access_request(req.clone());
        let mut held = HeldEvents::default();
        assert_eq!(held.arrived(&g, 'y', Held::KeyPress), None);
        assert_eq!(g.take(1.0).events, vec![InputEvent::Key(Key::X), InputEvent::Text("x".into())]);
        assert_eq!(g.take(1.1).events, vec![InputEvent::Text("你".into())], "typed with no key of its own: after the key's frame");
        assert!(g.focus_may_change(), "keys wait behind the request");
        assert_eq!(held.next(&g), None);
        assert_eq!(g.take(1.2).events, vec![InputEvent::Access(req)]);
        assert_eq!(held.next(&g), Some('y'), "after its frame");
        // Alt tapped moves focus to the menu bar: the same
        g.key_pressed(0xffe9, 64, 0);
        g.key_released(0xffe9, mask::MOD1);
        assert!(g.focus_may_change());
    }

    /// Text typed with no key `Key` names (GTK's simple input method types every character by
    /// a commit), then Alt+F before a frame: the Alt is F's, not the text's.
    #[test]
    fn text_typed_alone_keeps_the_modifiers_it_was_typed_with() {
        let alt = 0xffe9;
        let mut g = GtkInput::new();
        g.commit("ы");
        g.key_pressed(alt, 64, 0);
        g.key_pressed(b'f' as u32, 41, mask::MOD1);
        let typed = g.take(1.0);
        assert_eq!((typed.events, typed.modifiers.alt), (vec![InputEvent::Text("ы".into())], false));
        let alt_f = g.take(1.1);
        assert_eq!((alt_f.events, alt_f.modifiers.alt), (vec![InputEvent::Key(Key::F)], true));
    }

    /// A press on "Delete", then another grab takes the pointer (or a modal dialog shadows the
    /// widget) with the button held: it's let go at no place, and Delete isn't clicked.
    #[test]
    fn a_button_let_go_for_the_user_clicks_nothing() {
        for let_go in [GtkInput::grab_broken as fn(&mut GtkInput), |g| g.buttons_in_state(0)] {
            let mut ctx = context();
            let rect = Rect::from_min_size(Vec2::ZERO, vec2(400.0, 300.0));
            let mut clicks = 0;
            let mut frame = |ctx: &mut Context, input: UiInput| {
                ctx.run(input, rect, |ui: &mut Ui| {
                    if ui.button("Delete").clicked() {
                        clicks += 1;
                    }
                })
            };
            let p = frame(&mut ctx, UiInput::default()).access.find(fabric_ui::Role::Button, "Delete").unwrap().rect.center();
            let mut g = GtkInput::new();
            g.pointer_moved(p.x as f64, p.y as f64);
            g.button(1, true);
            frame(&mut ctx, g.take(1.0));
            let_go(&mut g);
            let mut pointers = Vec::new();
            while g.has_events() {
                let i = g.take(1.1);
                pointers.push(i.pointer);
                frame(&mut ctx, i);
            }
            frame(&mut ctx, g.take(1.2));
            assert_eq!((clicks, pointers), (0, vec![None]));
        }
    }

    #[test]
    fn alt_tapped_alone_is_an_event_and_alt_with_a_key_is_not() {
        // GDK's Alt_L
        let alt = 0xffe9;
        let mut g = GtkInput::new();
        g.key_pressed(alt, 64, 0);
        g.key_released(alt, mask::MOD1);
        assert_eq!(g.take(1.0).events, vec![InputEvent::AltTapped]);
        g.key_pressed(alt, 64, 0);
        g.key_pressed(b'f' as u32, 41, mask::MOD1);
        g.key_released(alt, mask::MOD1);
        assert_eq!(g.take(1.1).events, vec![InputEvent::Key(Key::F)], "Alt+F isn't a tap");
    }

    #[test]
    fn alt_let_go_while_shift_is_held_is_still_let_go() {
        let (alt, shift, meta) = (0xffe9, 0xffe1, 0xffe7);
        let mut g = GtkInput::new();
        // Alt, then Shift; Alt let go first, which with Shift held is Meta_L
        g.key_pressed(alt, 64, 0);
        g.key_pressed(shift, 50, mask::MOD1);
        g.key_released(meta, mask::MOD1 | mask::SHIFT);
        g.key_released(shift, mask::SHIFT);
        assert!(g.take(1.0).events.is_empty(), "Alt+Shift isn't a tap");
        // A tap after it is one
        g.key_pressed(alt, 64, 0);
        g.key_released(alt, mask::MOD1);
        assert_eq!(g.take(1.1).events, vec![InputEvent::AltTapped]);
    }

    /// The frames waiting, each one's events.
    fn frames(g: &mut GtkInput) -> Vec<Vec<InputEvent>> {
        std::iter::from_fn(|| g.has_events().then(|| g.take(1.0).events)).collect()
    }

    /// The wheel turned over A, then the pointer moved over B, before the next frame (GTK's
    /// motion keeps coming while input waits for the clipboard): the frame has the wheel where
    /// it turned, so A scrolls, not B.
    #[test]
    fn the_wheel_turns_where_the_pointer_was_when_it_turned() {
        let mut g = GtkInput::new();
        g.pointer_moved(10.0, 10.0);
        g.scroll(Scroll::Down);
        g.pointer_moved(200.0, 50.0);
        let turned = g.take(1.0);
        assert_eq!((turned.pointer, turned.wheel), (Some(vec2(10.0, 10.0)), vec2(0.0, -40.0)), "over A");
        let after = g.take(1.1);
        assert_eq!((after.pointer, after.wheel), (Some(vec2(200.0, 50.0)), vec2(0.0, 0.0)), "then at B");
        // Behind the paste's wait
        ctrl_v(&mut g);
        g.take(1.2);
        let id = g.wants_paste().unwrap();
        g.pointer_moved(10.0, 10.0);
        g.scroll(Scroll::Up);
        g.pointer_moved(200.0, 50.0);
        let a = Some(Id::new("a"));
        assert!(g.paste_reply(id, a, a, Some("x".into())));
        assert_eq!(g.take(1.3).events, vec![InputEvent::Paste("x".into())]);
        let turned = g.take(1.4);
        assert_eq!((turned.pointer, turned.wheel), (Some(vec2(10.0, 10.0)), vec2(0.0, 40.0)), "over A");
        assert_eq!(g.take(1.5).pointer, Some(vec2(200.0, 50.0)));
    }

    /// Keys pressed before a frame (fast typing, a key repeating, keys held behind a click or
    /// the paste's wait) have a frame each, with their own text and in order; text with no key
    /// of its own after a key has a frame of its own too.
    #[test]
    fn keys_pressed_before_a_frame_have_a_frame_each() {
        let (down, escape) = (0xff54, 0xff1b);
        let key = |k| vec![InputEvent::Key(k)];
        let typed = |k, t: &str| vec![InputEvent::Key(k), InputEvent::Text(t.into())];
        let text = |t: &str| vec![InputEvent::Text(t.into())];
        let mut g = GtkInput::new();
        // Down, Down, then x typed through GTK's simple input method (a commit while it has x)
        type_key(&mut g, down, 116, None);
        type_key(&mut g, down, 116, None);
        let mark = g.key_pressed(b'x' as u32, 53, 0);
        g.commit("x");
        g.key_filtered(mark, true, Some('x'));
        assert_eq!(frames(&mut g), vec![key(Key::Down), key(Key::Down), typed(Key::X, "x")]);
        // Escape, then x through an asynchronous input method, which takes x and types it later
        type_key(&mut g, escape, 9, None);
        let mark = g.key_pressed(b'x' as u32, 53, 0);
        g.key_filtered(mark, true, Some('x'));
        g.commit("x");
        assert_eq!(frames(&mut g), vec![key(Key::Escape), text("x")]);
        // A character no `Key` names, after a key and its text
        type_key(&mut g, b'a' as u32, 38, Some('a'));
        type_key(&mut g, 0xe9, 26, Some('é'));
        assert_eq!(frames(&mut g), vec![typed(Key::A, "a"), text("é")]);
        // Held behind a click, until its frame has run
        g.button(1, true);
        g.button(1, false);
        let mut held = HeldEvents::default();
        for c in ['p', 'q'] {
            assert_eq!(held.arrived(&g, c, Held::KeyPress), None);
        }
        assert!(g.take(1.0).primary.pressed);
        // Each key goes on once the one before it has had its frame
        let mut typed_after = Vec::new();
        while let Some(c) = held.next(&g) {
            type_key(&mut g, c as u32, 0, Some(c));
            typed_after.extend(frames(&mut g));
        }
        assert_eq!(typed_after, vec![typed(Key::P, "p"), typed(Key::Q, "q")]);
        // Behind the paste's wait
        ctrl_v(&mut g);
        type_key(&mut g, b'r' as u32, 27, Some('r'));
        type_key(&mut g, b's' as u32, 39, Some('s'));
        assert_eq!(g.take(1.0).events, key(Key::V));
        let id = g.wants_paste().unwrap();
        assert!(!g.has_events());
        let a = Some(Id::new("a"));
        assert!(g.paste_reply(id, a, a, Some("x".into())));
        assert_eq!(frames(&mut g), vec![vec![InputEvent::Paste("x".into())], typed(Key::R, "r"), typed(Key::S, "s")]);
    }

    /// A widget's keys through `HeldEvents` and a Hangul input method, as `FabricArea` hands
    /// them on: each key goes to the input method when the field focused has it on.
    struct Typing {
        g: GtkInput,
        held: HeldEvents<(u32, Option<char>)>,
        /// The input method is on (a text field focused).
        on: bool,
        /// Every frame's events, in order.
        frames: Vec<Vec<InputEvent>>,
    }

    impl Typing {
        fn new(on: bool) -> Typing {
            let mut g = GtkInput::new();
            if on {
                g.ime_changed(ImeChange::On);
            }
            Typing { g, held: HeldEvents::default(), on, frames: Vec::new() }
        }

        fn press(&mut self, keyval: u32, c: Option<char>) {
            if let Some(k) = self.held.arrived(&self.g, (keyval, c), Held::KeyPress) {
                self.handle(k);
            }
        }

        /// `area.rs`'s `key_pressed`, with Hangul's input method composing "g" as "ㅎ".
        fn handle(&mut self, (keyval, c): (u32, Option<char>)) {
            let mark = self.g.key_pressed(keyval, 0, 0);
            let taken = self.on && c == Some('g');
            if taken {
                self.g.preedit("ㅎ", 1);
            }
            self.g.key_filtered(mark, taken, c);
        }

        /// A frame, which leaves the input method `on` (and resets it when that changed, as
        /// `apply` does: Hangul drops what it composed), then the keys held go on.
        fn frame(&mut self, on: bool) {
            self.frames.push(self.g.take(1.0).events);
            let change = match (self.on, on) {
                (false, true) => ImeChange::On,
                (true, false) => ImeChange::Off,
                _ => ImeChange::Same,
            };
            self.on = on;
            self.g.ime_changed(change);
            if change == ImeChange::Off {
                self.g.ime_resetting(true);
                self.g.preedit("", 0);
                self.g.ime_resetting(false);
            }
            while let Some(k) = self.held.next(&self.g) {
                self.handle(k);
            }
        }

        /// Frames until nothing waits, each leaving the input method as it is.
        fn settle(&mut self) -> Vec<Vec<InputEvent>> {
            while self.g.has_events() {
                let on = self.on;
                self.frame(on);
            }
            std::mem::take(&mut self.frames)
        }
    }

    /// A context menu has focus (input method off) over a text field with Hangul on: Escape,
    /// then g before Escape's frame, which gives focus back to the field. The g is the field's
    /// input method's, composing "ㅎ", not typed raw.
    #[test]
    fn a_key_after_escape_goes_to_the_input_method_of_the_field_escape_focuses() {
        let mut t = Typing::new(false);
        t.press(0xff1b, None);
        t.press(b'g' as u32, Some('g'));
        // Escape's frame closes the menu: the field is focused again
        t.frame(true);
        let frames = t.settle();
        let events: Vec<_> = frames.concat();
        assert!(events.contains(&InputEvent::Ime(Ime::Preedit { text: "ㅎ".into(), cursor: Some((1, 1)) })), "{events:?}");
        assert!(!events.contains(&InputEvent::Text("g".into())) && !events.contains(&InputEvent::Key(Key::G)), "{events:?}");
    }

    /// A dialog's text field with Hangul on: Enter confirms, moving focus to a list (input
    /// method off), then g before Enter's frame. The list gets g for its type-ahead, not the
    /// field's input method, which would drop it once turned off.
    #[test]
    fn a_key_after_enter_goes_to_the_list_enter_focuses() {
        let mut t = Typing::new(true);
        t.press(0xff0d, None);
        t.press(b'g' as u32, Some('g'));
        // Enter's frame focuses the list
        t.frame(false);
        let frames = t.settle();
        // (The input method's events with no key of their own have frames apart from the keys)
        assert_eq!(frames, vec![vec![InputEvent::Ime(Ime::Enabled)], vec![InputEvent::Key(Key::Enter)], vec![InputEvent::Ime(Ime::Disabled)], vec![InputEvent::Key(Key::G), InputEvent::Text("g".into())]]);
    }

    /// What a frame's widgets saw: its input (where the pointer was, for a frame whose buttons
    /// changed or wheel turned, and when its buttons changed, and its modifiers, for a frame
    /// with any of those or a key or typed text), "Open" clicked, double clicked and clicked
    /// with the secondary button, and the field's text.
    #[derive(Debug, PartialEq)]
    struct Seen {
        events: Vec<InputEvent>,
        primary: fabric_ui::ButtonState,
        secondary: fabric_ui::ButtonState,
        wheel: Vec2,
        at: Option<Option<Vec2>>,
        click_time: Option<f64>,
        modifiers: Option<Modifiers>,
        open: (bool, bool, bool),
        field: String,
    }

    impl Seen {
        /// Whether anything happened in the frame.
        fn happened(&self) -> bool {
            !self.events.is_empty() || self.at.is_some()
        }
    }

    /// A UI with "Open" and a field, run a frame at a time.
    struct App {
        ctx: Context,
        field: String,
    }

    impl App {
        fn new() -> App {
            let ctx = context();
            App { ctx, field: String::new() }
        }

        fn frame(&mut self, input: UiInput) -> (Seen, fabric_ui::FrameOutput) {
            let rect = Rect::from_min_size(Vec2::ZERO, vec2(400.0, 300.0));
            let mut seen = None;
            let field = &mut self.field;
            let out = self.ctx.run(input, rect, |ui: &mut Ui| {
                // (The input before widgets take their keys from it)
                let i = ui.ctx().input();
                let clicked = i.primary.pressed || i.primary.released || i.secondary.pressed || i.secondary.released;
                let changed = clicked || i.wheel != Vec2::ZERO;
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
        fn places(&mut self) -> ((Vec2, Id), (Vec2, Id)) {
            let out = self.frame(UiInput::default()).1;
            let at = |role, label| out.access.find(role, label).map(|n| (n.rect.center(), n.id)).unwrap();
            (at(fabric_ui::Role::Button, "Open"), at(fabric_ui::Role::TextInput, "Name"))
        }
    }

    /// An event as `FabricArea` gets it from GTK, or other input it holds in order with them
    /// (`area.rs`'s `Pending`).
    #[derive(Clone, Debug)]
    enum Ev {
        Move(Vec2),
        /// GDK's button, down or up.
        Button(u32, bool),
        /// The wheel turned a notch down.
        Scroll,
        Key { keyval: u32, keycode: u16, c: Option<char>, down: bool },
        /// The input method composing (its caret at the end), and typing.
        Preedit(&'static str),
        Commit(&'static str),
        /// A screen reader's request.
        Access(fabric_ui::AccessRequest),
    }

    /// `App` fed as `FabricArea` feeds it: each event held behind keys waiting (`HeldEvents`),
    /// handed to `GtkInput` with when it came and GDK's modifier state then (`state`), and the
    /// events held handed on after each frame, which answers the clipboard (`clipboard`) after
    /// the paste shortcut.
    struct Area {
        app: App,
        g: GtkInput,
        held: HeldEvents<(Ev, f64, u32)>,
        state: u32,
        clipboard: Option<String>,
    }

    impl Area {
        fn new() -> Area {
            Area { app: App::new(), g: GtkInput::new(), held: HeldEvents::default(), state: 0, clipboard: None }
        }

        fn arrive(&mut self, e: Ev, came: f64) {
            let kind = match &e {
                &Ev::Key { keyval, keycode, down, .. } => self.held.key(keyval, keycode, self.state, down),
                Ev::Button(_, true) => Held::Press,
                Ev::Access(r) => Held::access(r),
                Ev::Preedit(_) | Ev::Commit(_) => {
                    if let Some(e) = self.held.ime(&self.g, (e, came, self.state)) {
                        self.handle(e);
                    }
                    return;
                }
                _ => Held::Other,
            };
            if let Some(e) = self.held.arrived(&self.g, (e, came, self.state), kind) {
                self.handle(e);
            }
        }

        fn handle(&mut self, (e, came, state): (Ev, f64, u32)) {
            match e {
                Ev::Move(p) => {
                    self.g.pointer_moved(p.x as f64, p.y as f64);
                    self.g.set_modifiers(state);
                }
                Ev::Button(b, down) => {
                    if down {
                        self.g.set_modifiers(state);
                    }
                    self.g.button_timed(b, down, came);
                }
                Ev::Scroll => {
                    self.g.set_modifiers(state);
                    self.g.scroll(Scroll::Down);
                }
                Ev::Key { keyval, keycode, c, down: true } => {
                    let mark = self.g.key_pressed(keyval, keycode, state);
                    self.g.key_filtered(mark, false, c);
                }
                Ev::Key { keyval, down: false, .. } => self.g.key_released(keyval, state),
                Ev::Preedit(t) => self.g.preedit(t, t.chars().count() as i32),
                Ev::Commit(t) => self.g.commit(t),
                Ev::Access(r) => self.g.access_request(r),
            }
        }

        fn frame(&mut self, t: f64) -> Seen {
            let seen = self.app.frame(self.g.take(t)).0;
            if let Some(id) = self.g.wants_paste() {
                let focused = self.app.ctx.focused();
                self.g.paste_reply(id, focused, focused, self.clipboard.take());
            }
            while let Some(e) = self.held.next(&self.g) {
                self.handle(e);
            }
            seen
        }
    }

    /// Keys in a step: keyval, keycode, `Key`, text, and whether it's a repeat.
    type K = (u32, u16, Option<Key>, Option<char>, bool);

    /// What happens before a frame: its time, whether the pointer is on the field (else on
    /// "Open"), its buttons (primary, down) and when each came (none: at the frame's time), middle
    /// clicks after them, a wheel notch, GDK's modifier state, keys, and what comes after them.
    #[derive(Clone, Default)]
    struct Step {
        time: f64,
        on_field: bool,
        buttons: Vec<(bool, bool)>,
        came: Vec<f64>,
        middle: u32,
        wheel: bool,
        state: u32,
        keys: Vec<K>,
        extra: Vec<Extra>,
    }

    /// Other input in a step.
    #[derive(Clone)]
    enum Extra {
        AltTapped,
        /// The paste shortcut (the step's state holds Ctrl), and the clipboard's text it pastes.
        Paste(&'static str),
        /// The input method composing (its caret at the end), and committing.
        Preedit(&'static str),
        Commit(&'static str),
        /// A screen reader's request, for "Open" (else the field).
        Access(bool, fabric_ui::AccessAction),
    }

    fn drain(steps: &mut Vec<Step>, frames: usize) {
        let last = steps.last().unwrap().time;
        steps.extend((1..=frames).map(|n| Step { time: last + n as f64 / 64.0, on_field: true, ..Default::default() }));
    }

    /// Clicks, keys typed faster than frames, a key repeating, text typed alone, the wheel, a
    /// fast double click whose second press comes in the frame the first click's release does,
    /// both buttons clicked before one frame, and a click with a key, then the clicks again with
    /// nothing waiting and a click with the wheel; then a click whose press and release came at
    /// different times before its frame, keys with the modifiers changing between them while
    /// they wait, the paste shortcut with a key after it, the input method, Alt tapped, a screen
    /// reader's requests and more keys than `MAX_HELD_KEYS` typed at once; a double click whose
    /// first click is in one frame and second in two; a screen reader's requests and the input
    /// method's events while keys are held, a Click moving focus to "Open" ahead of a key typed
    /// before it; and a click of each button and Alt tapped in each of many frames, so more than
    /// `MAX_HELD_FRAMES` frames would wait. Through `GtkInput` as `FabricArea` gives them and as
    /// a `UiInput` a frame (`InputQueue`'s promise): the widgets see the same, in the same order,
    /// and the clicks timed by when they came. (GTK holds a key pressed while keys wait before it
    /// reaches the queue, so it's seen a frame or so later; popup surfaces are the host's, tested
    /// with input given whole.)
    #[test]
    fn input_through_gtk_is_seen_as_input_given_whole() {
        use fabric_ui::{AccessAction, AccessRequest, MAX_HELD_FRAMES, MAX_HELD_KEYS};
        let key = |keyval: u32, keycode: u16, k: Key| (keyval, keycode, Some(k), char::from_u32(keyval), false);
        let (a, b, c) = (key(0x61, 38, Key::A), key(0x62, 56, Key::B), key(0x63, 54, Key::C));
        let backspace = |repeat| (0xff08, 22, Some(Key::Backspace), None, repeat);
        let s = |n: f64| n / 16.0;
        let u = |n: f64| n / 64.0;
        let mut steps: Vec<Step> = vec![
            Step { time: s(1.0), on_field: true, buttons: vec![(true, true), (true, false)], ..Default::default() },
            Step { time: s(2.0), on_field: true, keys: vec![a, b, c], ..Default::default() },
            Step { time: s(3.0), on_field: true, keys: vec![backspace(false), backspace(true), backspace(true)], ..Default::default() },
            Step { time: s(4.0), on_field: true, wheel: true, ..Default::default() },
            Step { time: s(5.0), on_field: true, keys: vec![(0xe9, 100, None, Some('é'), false)], ..Default::default() },
            Step { time: s(6.0), buttons: vec![(true, true)], ..Default::default() },
            Step { time: s(7.0), buttons: vec![(true, false), (true, true)], ..Default::default() },
            Step { time: s(8.0), buttons: vec![(true, false)], ..Default::default() },
            Step { time: 2.0, buttons: vec![(true, true), (true, false), (false, true), (false, false)], ..Default::default() },
            Step { time: 2.0 + s(1.0), on_field: true, buttons: vec![(true, true), (true, false)], keys: vec![(0xff09, 23, Some(Key::Tab), None, false)], ..Default::default() },
        ];
        drain(&mut steps, 39);
        // The same with nothing waiting, and a click with the wheel
        steps.extend([
            Step { time: 3.0, buttons: vec![(true, true)], ..Default::default() },
            Step { time: 3.0 + s(1.0), buttons: vec![(true, false), (true, true)], ..Default::default() },
            Step { time: 3.0 + s(2.0), buttons: vec![(true, false)], ..Default::default() },
            Step { time: 4.0, buttons: vec![(true, true), (true, false), (false, true), (false, false)], ..Default::default() },
            Step { time: 5.0, on_field: true, buttons: vec![(true, true), (true, false)], wheel: true, ..Default::default() },
        ]);
        drain(&mut steps, 39);
        // Events at their own times, the modifiers changing, the paste shortcut, the input
        // method, Alt, a screen reader, and the bound on keys
        let left = (0xff51, 113, Some(Key::Left), None, false);
        steps.extend([
            Step { time: 6.0, on_field: true, buttons: vec![(true, true), (true, false)], came: vec![6.0 - u(3.0), 6.0 - u(1.0)], ..Default::default() },
            Step { time: 6.0 + u(1.0), on_field: true, keys: vec![key(0x78, 53, Key::X), key(0x79, 29, Key::Y), key(0x7a, 52, Key::Z)], ..Default::default() },
            Step { time: 6.0 + u(2.0), on_field: true, state: mask::SHIFT, keys: vec![left, left], ..Default::default() },
            Step { time: 6.0 + u(3.0), on_field: true, keys: vec![key(0x71, 24, Key::Q)], ..Default::default() },
            Step { time: 6.0 + u(4.0), on_field: true, state: mask::CONTROL, extra: vec![Extra::Paste("P")], ..Default::default() },
            Step { time: 6.0 + u(5.0), on_field: true, keys: vec![key(0x72, 27, Key::R)], ..Default::default() },
            Step { time: 6.0 + u(6.0), extra: vec![Extra::AltTapped], ..Default::default() },
        ]);
        drain(&mut steps, 20);
        steps.extend([
            Step { time: 7.0, on_field: true, extra: vec![Extra::Preedit("ㅎ"), Extra::Preedit("하"), Extra::Commit("한")], ..Default::default() },
            Step { time: 7.0 + u(1.0), extra: vec![Extra::Access(true, AccessAction::Click), Extra::Access(false, AccessAction::Focus)], ..Default::default() },
            Step { time: 7.0 + u(2.0), on_field: true, keys: vec![key(0x6b, 45, Key::K); MAX_HELD_KEYS + 8], ..Default::default() },
        ]);
        drain(&mut steps, 80);
        // A double click by its presses, 0.3125 s apart, though its releases reach frames 0.4375 s apart
        steps.extend([
            Step { time: 9.0 + u(9.0), buttons: vec![(true, true), (true, false)], came: vec![9.0, 9.0 + u(8.0)], ..Default::default() },
            Step { time: 9.0 + u(21.0), buttons: vec![(true, true)], came: vec![9.0 + u(20.0)], ..Default::default() },
            Step { time: 9.0 + u(29.0), buttons: vec![(true, false)], came: vec![9.0 + u(28.0)], ..Default::default() },
        ]);
        drain(&mut steps, 4);
        // (2026-12-03 review: a screen reader's requests and the input method's events went
        // straight into the queue, ahead of keys held before them, so the Click focused "Open"
        // before n was typed in the field, and n was lost)
        steps.extend([
            Step { time: 9.75, on_field: true, extra: vec![Extra::Access(false, AccessAction::Focus)], ..Default::default() },
            Step {
                time: 9.75 + u(1.0),
                on_field: true,
                keys: vec![key(0x6d, 58, Key::M), key(0x6e, 57, Key::N)],
                extra: vec![Extra::Access(true, AccessAction::Click), Extra::Preedit("ㄱ"), Extra::Commit("가"), Extra::Access(false, AccessAction::Focus), Extra::Preedit("ㄴ"), Extra::Commit("나")],
                ..Default::default()
            },
        ]);
        drain(&mut steps, 12);
        // Three frames' events a frame: past `MAX_HELD_FRAMES`, those that would start another
        // are dropped
        steps.extend((0..MAX_HELD_FRAMES / 2 + 10).map(|n| Step {
            time: 10.0 + u(n as f64),
            buttons: vec![(true, true), (true, false), (false, true), (false, false)],
            extra: vec![Extra::AltTapped],
            ..Default::default()
        }));
        drain(&mut steps, 2 * MAX_HELD_FRAMES);
        // A click, a middle click and a click, quickly: not a double click
        steps.extend([
            Step { time: 16.0, buttons: vec![(true, true), (true, false)], ..Default::default() },
            Step { time: 16.0 + u(4.0), middle: 1, ..Default::default() },
            Step { time: 16.0 + u(8.0), buttons: vec![(true, true), (true, false)], ..Default::default() },
        ]);
        drain(&mut steps, 2);

        // A `UiInput` a frame, as a host builds them
        let mut app = App::new();
        let ((open, open_id), (field, field_id)) = app.places();
        let target = |on_open: bool| if on_open { open_id } else { field_id };
        let mut down = [fabric_ui::ButtonState::default(); 2];
        let mut whole = Vec::new();
        for step in &steps {
            for &(primary, d) in &step.buttons {
                down[usize::from(!primary)].change(d);
            }
            let mut events = Vec::new();
            let mut key_repeats = Vec::new();
            for &(_, _, k, t, repeat) in &step.keys {
                if let Some(k) = k {
                    if repeat {
                        key_repeats.push(events.len());
                    }
                    events.push(InputEvent::Key(k));
                }
                events.extend(t.filter(|_| !convert::is_shortcut(convert::modifiers(step.state))).map(|t| InputEvent::Text(t.to_string())));
            }
            for e in &step.extra {
                match e {
                    Extra::AltTapped => events.push(InputEvent::AltTapped),
                    Extra::Paste(t) => events.extend([InputEvent::Key(Key::V), InputEvent::Paste(t.to_string())]),
                    Extra::Preedit(t) => events.push(InputEvent::Ime(convert::preedit(t, t.chars().count() as i32))),
                    Extra::Commit(t) => events.push(InputEvent::Ime(Ime::Commit(t.to_string()))),
                    Extra::Access(on_open, action) => events.push(InputEvent::Access(AccessRequest { target: target(*on_open), action: action.clone() })),
                }
            }
            let pointer = Some(if step.on_field { field } else { open });
            let wheel = if step.wheel { convert::scroll_delta(Scroll::Down) } else { Vec2::ZERO };
            let input = UiInput { pointer, primary: down[0], secondary: down[1], wheel, modifiers: convert::modifiers(step.state), events, key_repeats, time: step.time, button_time: step.came.first().copied(), other_presses: step.middle, ..Default::default() };
            whole.push(app.frame(input).0);
            for b in &mut down {
                (b.pressed, b.released) = (false, false);
            }
        }

        // Through GTK
        let mut area = Area::new();
        area.app.places();
        let mut seen = Vec::new();
        for step in &steps {
            let t = step.time;
            area.state = step.state;
            area.arrive(Ev::Move(if step.on_field { field } else { open }), step.came.first().copied().unwrap_or(t));
            for (i, &(primary, d)) in step.buttons.iter().enumerate() {
                area.arrive(Ev::Button(if primary { 1 } else { 3 }, d), step.came.get(i).copied().unwrap_or(t));
            }
            // (A middle button's release goes on to GTK: `FabricArea` gives only its press)
            for _ in 0..step.middle {
                area.arrive(Ev::Button(2, true), t);
            }
            if step.wheel {
                area.arrive(Ev::Scroll, t);
            }
            for (i, &(keyval, keycode, _, c, _)) in step.keys.iter().enumerate() {
                area.arrive(Ev::Key { keyval, keycode, c, down: true }, t);
                // (A key repeating is let go after its last repeat)
                if !step.keys.get(i + 1).is_some_and(|k| k.1 == keycode && k.4) {
                    area.arrive(Ev::Key { keyval, keycode, c, down: false }, t);
                }
            }
            for e in &step.extra {
                match e {
                    Extra::AltTapped => {
                        area.arrive(Ev::Key { keyval: 0xffe9, keycode: 64, c: None, down: true }, t);
                        area.state = step.state | mask::MOD1;
                        area.arrive(Ev::Key { keyval: 0xffe9, keycode: 64, c: None, down: false }, t);
                        area.state = step.state;
                    }
                    Extra::Paste(text) => {
                        area.arrive(Ev::Key { keyval: 0x76, keycode: 55, c: Some('v'), down: true }, t);
                        area.arrive(Ev::Key { keyval: 0x76, keycode: 55, c: Some('v'), down: false }, t);
                        area.clipboard = Some(text.to_string());
                    }
                    Extra::Preedit(text) => area.arrive(Ev::Preedit(text), t),
                    Extra::Commit(text) => area.arrive(Ev::Commit(text), t),
                    Extra::Access(on_open, action) => area.arrive(Ev::Access(AccessRequest { target: target(*on_open), action: action.clone() }), t),
                }
            }
            seen.push((step.time, area.frame(t)));
        }
        let happened = |s: Vec<(f64, Seen)>| s.into_iter().filter(|s| s.1.happened()).collect::<Vec<_>>();
        let (whole, seen) = (happened(whole.into_iter().zip(&steps).map(|(s, step)| (step.time, s)).collect()), happened(seen));
        for (n, (seen, whole)) in seen.iter().zip(&whole).enumerate() {
            assert_eq!(seen.1, whole.1, "frame {n} with something, at {} through GTK and {} given whole", seen.0, whole.0);
        }
        assert_eq!(seen.len(), whole.len());
        let before = |t: f64| seen.iter().filter(move |s| s.0 < t).map(|s| &s.1);
        assert_eq!(before(6.0).next_back().unwrap().field, "aé");
        let doubles: Vec<_> = before(10.0).filter(|s| s.open.1).map(|s| s.click_time.unwrap()).collect();
        assert_eq!(doubles, [7.0 / 16.0, 3.0625, 9.4375]);
        assert_eq!(before(6.0).filter(|s| s.open.2).count(), 2, "the secondary clicks");
        // The keys with Shift selected two letters, which q replaced; pasted text came before
        // the key after the shortcut, the input method's text after them, and keys past the
        // bound were dropped
        let typed = before(9.0).next_back().unwrap().field.clone();
        assert!(typed.starts_with("aéxqPr한k"), "{typed}");
        assert!(typed.len() < "aéxqPr한".len() + MAX_HELD_KEYS + 8, "keys past the bound dropped: {typed}");
        let events = |e: &InputEvent| before(9.0).flat_map(|s| s.events.iter()).filter(|x| *x == e).count();
        assert_eq!((events(&InputEvent::AltTapped), events(&InputEvent::Paste("P".into()))), (1, 1));
        assert!(before(9.0).any(|s| s.open.0 && s.at.is_none()), "the screen reader's click");
        let held_then = before(10.0).next_back().unwrap().field.clone();
        assert!(held_then.ends_with("mn가나"), "the keys before the Click, and the input method's text, typed in the field: {held_then}");
        let made = MAX_HELD_FRAMES / 2 + 10;
        let last: Vec<_> = seen.iter().filter(|s| s.0 >= 10.0).map(|s| &s.1).collect();
        let counts = (last.iter().filter(|s| s.open.0).count(), last.iter().filter(|s| s.open.2).count(), last.iter().filter(|s| s.events.contains(&InputEvent::AltTapped)).count());
        assert!(counts.0 + counts.1 + counts.2 < 3 * made, "{counts:?} of {made} each");
        // A middle click between two clicks starts the count again, as GDK counts
        let after: Vec<_> = seen.iter().filter(|s| s.0 >= 16.0).map(|s| s.1.open).collect();
        assert_eq!(after.iter().filter(|o| o.0).count(), 2);
        assert!(!after.iter().any(|o| o.1), "no double click");
    }

    /// Clicks held behind keys are timed by when they came (`button_timed`), not by the
    /// frames that take them: two half a second apart aren't a double click when frames then
    /// come quickly, and two an eighth of a second apart are one when frames then come slowly.
    #[test]
    fn clicks_that_waited_are_double_clicks_by_when_they_came() {
        let run = |gap: f64, frames: &[f64]| {
            let mut area = Area::new();
            let ((open, _), _) = area.app.places();
            area.arrive(Ev::Move(open), 0.0);
            for (keyval, keycode) in [(0x61, 38), (0x62, 56), (0x63, 54)] {
                area.arrive(Ev::Key { keyval, keycode, c: None, down: true }, 0.0);
                area.arrive(Ev::Key { keyval, keycode, c: None, down: false }, 0.0);
            }
            let mut seen = vec![area.frame(0.0)];
            for t in [gap, 2.0 * gap] {
                area.arrive(Ev::Button(1, true), t);
                area.arrive(Ev::Button(1, false), t);
                seen.push(area.frame(t));
            }
            seen.extend(frames.iter().map(|&t| area.frame(t)));
            seen.into_iter().filter(|s| s.open.0).map(|s| s.open.1).collect::<Vec<_>>()
        };
        assert_eq!(run(0.5, &[1.0 + 1.0 / 64.0, 1.0 + 2.0 / 64.0]), [false, false], "half a second apart");
        assert_eq!(run(0.125, &[1.0, 2.0]), [false, true], "an eighth of a second apart");
    }
}
