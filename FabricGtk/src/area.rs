//! `FabricArea`: a GTK drawing area showing a Fabric UI. Each frame is drawn with wgpu into an
//! image (`fabric_ui::OffscreenRenderer`) that cairo paints, and the widget's pointer, key,
//! scroll, focus and input method signals become the next frame's `UiInput`.

use crate::convert::{self, Scroll};
use crate::input::{GtkInput, Held, HeldEvents, focus_entered};
use fabric_ui::{Color, Context, CursorIcon, FrameOutput, Id, ImageFormat, ImeChange, ImeFocus, OffscreenError, OffscreenRenderer, PasteId, Rect, TabOut, Ui, Vec2, vec2};
use gtk::prelude::*;
use gtk::{cairo, gdk, glib};
use std::cell::{Cell, RefCell, RefMut};
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::Instant;

type App = Box<dyn FnMut(&mut Ui)>;

/// Input held behind keys waiting (see `HeldEvents`), in the order it came: GDK's events, and
/// what reaches the UI's input other ways, which mustn't get ahead of them.
enum Pending {
    /// A GDK event, and when it came, on the frames' clock (`State::start`).
    Event(gdk::Event, f64),
    /// A screen reader's request.
    Access(fabric_ui::AccessRequest),
    /// The input method's preedit changed (its text, and its caret in characters).
    Preedit(String, i32),
    /// The input method typed this.
    Commit(String),
    /// Keyboard focus came into the widget by Tab (`true` for Shift+Tab: see `focus_entered`).
    TabIn(bool),
    /// A GTK grab elsewhere in the app let go of the buttons held here (`GtkInput::grab_broken`).
    LetGo,
    /// GTK placed the widget this far from where it was in its window (`GtkInput::widget_moved`),
    /// in order with the events, so those before it are in the old place's points.
    Moved(f64, f64),
}

/// How long input after the paste shortcut waits for the clipboard's text before going on
/// without it.
const PASTE_WAIT: std::time::Duration = std::time::Duration::from_secs(1);
type OutputHandler = Box<dyn FnMut(&FrameOutput)>;
/// A signal's handling, waiting for the state to be let go (see `when_free`).
type Later = Box<dyn FnOnce(&gtk::DrawingArea, &Rc<Shared>)>;

struct State {
    ctx: Context,
    input: GtkInput,
    /// Input held until what waits before them has run (see `HeldEvents`).
    held: HeldEvents<Pending>,
    renderer: OffscreenRenderer,
    app: App,
    /// Drawn under the UI; None is the theme's panel colour.
    clear: Option<Color>,
    /// The image cairo paints, kept while the size stays the same.
    surface: Option<cairo::ImageSurface>,
    start: Instant,
    /// The cursor last set on the widget's window.
    cursor: Option<CursorIcon>,
    /// Whether a text field has focus, so keys go through the input method, and which.
    ime: ImeFocus,
    last_ms: f64,
    last_error: Option<OffscreenError>,
}

/// What a frame asks of GTK, done once the state is let go: the input method's signals and
/// a handler for the frame's output can come back into it.
struct Asks {
    cursor: Option<CursorIcon>,
    ime_change: ImeChange,
    ime_area: Option<[i32; 4]>,
    copied: Option<String>,
    /// The frame ran the paste shortcut: the widget focused after it, for the clipboard's text.
    paste_for: Option<(PasteId, Id)>,
    /// A screen reader moved focus into the UI: the widget takes GTK's keyboard focus.
    grab_focus: bool,
    /// Tab went past the UI's first or last widget, and nothing brings focus back: GTK moves it
    /// on from here.
    tab_out: Option<TabOut>,
    repaint: bool,
    output: FrameOutput,
}

/// What the widget's signal handlers share. They get the widget itself as their first argument,
/// so none holds it (which would keep it alive for ever).
struct Shared {
    state: RefCell<State>,
    im: gtk::IMMulticontext,
    output_handler: RefCell<Option<OutputHandler>>,
    repaint_pending: Cell<bool>,
    /// A GTK grab elsewhere in the app shadowed the widget while a frame ran (the app opening a
    /// menu): the keys down are let go before the next key event is told apart.
    keys_lost: Cell<bool>,
    /// A frame asked for after a while (`FrameOutput::repaint_after`), until it's drawn.
    repaint_timer: RefCell<Option<glib::SourceId>>,
    /// When the area was made: the frames' clock (`State::start`), read with the state held.
    start: Instant,
    /// Signals that came while the state was held (the app's closure moving GTK's focus,
    /// sending an event, drawing): handled once it's let go, in the order they came.
    later: RefCell<VecDeque<Later>>,
    /// `later` is being handled.
    draining: Cell<bool>,
    /// An idle callback is asked for to handle `later`.
    drain_asked: Cell<bool>,
    /// The area was asked to draw while the state was held: it's drawn again after.
    missed_draw: Cell<bool>,
    /// Whether the last frame had a widget Tab stops at.
    tab_stops: Cell<bool>,
    /// The last frame's time and error, for `last_frame_ms` and `last_error` while a frame runs.
    last_ms: Cell<f64>,
    last_error: RefCell<Option<OffscreenError>>,
    /// Where GTK last placed the widget in its window (see `Pending::Moved`).
    placed: Cell<Option<(i32, i32)>>,
}

/// A GTK widget showing a Fabric UI. `app` describes the UI each frame, as the closure given to
/// `Context::run` does. It runs while the area draws: GTK signals it sets off (moving GTK's
/// focus, sending the area an event, drawing it, running a dialog) and the area's own methods
/// it calls wait for the frame to end, and then go on in order, except `context` and
/// `renderer`, which panic there (the frame holds them).
///
/// Frames are drawn when GTK draws the widget: after any input, and on the next frame while the
/// UI animates (`FrameOutput::needs_repaint`). Text copied in the UI goes to the clipboard, and
/// Ctrl+V pastes from it. Tab moves through the UI's widgets, and past the first or last on to
/// the window's other widgets (`Context::tab_wraps` is off; turn it on to keep Tab in the UI).
/// Cheap to clone: clones share the widget.
#[derive(Clone)]
pub struct FabricArea {
    area: gtk::DrawingArea,
    shared: Rc<Shared>,
}

impl FabricArea {
    /// An area drawing with a GPU device of its own. Call `gtk::init` first.
    pub fn new(app: impl FnMut(&mut Ui) + 'static) -> Result<FabricArea, OffscreenError> {
        let (device, queue) = fabric_ui::offscreen::headless_device()?;
        Ok(FabricArea::with_device(&device, &queue, app))
    }

    /// An area drawing with the app's device (to share textures with its other drawing).
    pub fn with_device(device: &wgpu::Device, queue: &wgpu::Queue, app: impl FnMut(&mut Ui) + 'static) -> FabricArea {
        let area = gtk::DrawingArea::new();
        area.set_can_focus(true);
        area.set_hexpand(true);
        area.set_vexpand(true);
        area.add_events(
            gdk::EventMask::POINTER_MOTION_MASK
                | gdk::EventMask::BUTTON_PRESS_MASK
                | gdk::EventMask::BUTTON_RELEASE_MASK
                | gdk::EventMask::SCROLL_MASK
                | gdk::EventMask::SMOOTH_SCROLL_MASK
                | gdk::EventMask::ENTER_NOTIFY_MASK
                | gdk::EventMask::LEAVE_NOTIFY_MASK
                | gdk::EventMask::KEY_PRESS_MASK
                | gdk::EventMask::KEY_RELEASE_MASK
                | gdk::EventMask::FOCUS_CHANGE_MASK,
        );
        let start = Instant::now();
        let mut ctx = Context::new();
        // Tab past either end moves on to the window's other widgets (round to this one again
        // when it's alone), as GTK's own widgets do
        ctx.tab_wraps = false;
        let state = State {
            ctx,
            input: GtkInput::new(),
            held: HeldEvents::default(),
            // Cairo's ARGB32 is BGRA in memory on little-endian machines, which is all wgpu runs on
            renderer: OffscreenRenderer::new(device, queue, [1, 1], ImageFormat::Bgra8),
            app: Box::new(app),
            clear: None,
            surface: None,
            start,
            cursor: None,
            ime: ImeFocus::default(),
            last_ms: 0.0,
            last_error: None,
        };
        let shared = Rc::new(Shared {
            state: RefCell::new(state),
            im: gtk::IMMulticontext::new(),
            output_handler: RefCell::new(None),
            repaint_pending: Cell::new(false),
            keys_lost: Cell::new(false),
            repaint_timer: RefCell::new(None),
            start,
            later: RefCell::default(),
            draining: Cell::new(false),
            drain_asked: Cell::new(false),
            missed_draw: Cell::new(false),
            tab_stops: Cell::new(false),
            last_ms: Cell::new(0.0),
            last_error: RefCell::new(None),
            placed: Cell::new(None),
        });
        connect_draw(&area, &shared);
        connect_pointer(&area, &shared);
        connect_keys(&area, &shared);
        connect_input_method(&area, &shared);
        FabricArea { area, shared }
    }

    /// The GTK widget, to put in a window or container.
    pub fn widget(&self) -> &gtk::DrawingArea {
        &self.area
    }

    /// The UI's context (theme, fonts, memory). Don't hold it while GTK may draw the area, and
    /// don't ask for it from inside the UI's closure (the frame holds it: this panics).
    pub fn context(&self) -> RefMut<'_, Context> {
        RefMut::map(self.shared.state.borrow_mut(), |s| &mut s.ctx)
    }

    /// The renderer, to register textures for `ui.image` with (`renderer(0)`, on its `device()`).
    /// Not from inside the UI's closure (the frame holds it: this panics).
    pub fn renderer(&self) -> RefMut<'_, OffscreenRenderer> {
        RefMut::map(self.shared.state.borrow_mut(), |s| &mut s.renderer)
    }

    /// The colour drawn under the UI; None (the start) is the theme's panel colour.
    pub fn set_clear_color(&self, clear: Option<Color>) {
        when_free(&self.area, &self.shared, move |area, shared| {
            shared.state.borrow_mut().clear = clear;
            area.queue_draw();
        });
    }

    /// Calls `f` with each frame's output after it's drawn (for its access tree, or what the app
    /// does with `wants_keyboard`).
    pub fn on_output(&self, f: impl FnMut(&FrameOutput) + 'static) {
        *self.shared.output_handler.borrow_mut() = Some(Box::new(f));
    }

    /// Adds a screen reader's request for the next frame. A Focus or Click that focuses a widget
    /// takes GTK's keyboard focus for the area too, so keys go there.
    pub fn access_request(&self, r: fabric_ui::AccessRequest) {
        let kind = Held::access(&r);
        input_event(&self.area, &self.shared, Pending::Access(r), kind);
    }

    /// Milliseconds the last frame took: laid out, drawn, read back and painted.
    pub fn last_frame_ms(&self) -> f64 {
        self.shared.last_ms.get()
    }

    /// Why the last frame couldn't be drawn, if it couldn't.
    pub fn last_error(&self) -> Option<OffscreenError> {
        self.shared.last_error.borrow().clone()
    }
}

fn connect_draw(area: &gtk::DrawingArea, shared: &Rc<Shared>) {
    area.connect_draw({
        let shared = shared.clone();
        move |area, cr| {
            // (Signals that came before it go into this frame)
            drain(area, &shared);
            // Asked to draw while a frame runs (the app drawing the area, or running a dialog
            // from its closure): drawn again once that frame is done
            let Ok(mut s) = shared.state.try_borrow_mut() else {
                shared.missed_draw.set(true);
                return glib::Propagation::Stop;
            };
            let asks = s.frame(area, cr);
            shared.tab_stops.set(s.ctx.has_tab_stops());
            shared.last_ms.set(s.last_ms);
            shared.last_error.replace(s.last_error.clone());
            drop(s);
            apply(area, &shared, asks);
            drain(area, &shared);
            if shared.missed_draw.take() {
                area.queue_draw();
            }
            glib::Propagation::Stop
        }
    });
    area.connect_scale_factor_notify(|area| area.queue_draw());
}

/// Asks for a frame on the widget's next frame clock tick (one a tick however often asked).
fn repaint_soon(area: &gtk::DrawingArea, shared: &Rc<Shared>) {
    if shared.repaint_pending.replace(true) {
        return;
    }
    let shared = Rc::downgrade(shared);
    area.add_tick_callback(move |area, _| {
        if let Some(shared) = shared.upgrade() {
            shared.repaint_pending.set(false);
        }
        area.queue_draw();
        glib::ControlFlow::Break
    });
}

/// Asks for a frame after `delay`, in place of any asked for by the frame before (each frame
/// says again what it waits for).
fn repaint_later(area: &gtk::DrawingArea, shared: &Rc<Shared>, delay: Option<std::time::Duration>) {
    if let Some(old) = shared.repaint_timer.take() {
        old.remove();
    }
    let Some(delay) = delay else { return };
    let (weak, area) = (Rc::downgrade(shared), area.downgrade());
    let id = glib::timeout_add_local_once(delay, move || {
        if let (Some(shared), Some(area)) = (weak.upgrade(), area.upgrade()) {
            // (Gone once it has run: not to be removed)
            shared.repaint_timer.take();
            area.queue_draw();
        }
    });
    shared.repaint_timer.replace(Some(id));
}

/// Runs `f`, a signal's handling, now when nothing holds the state and nothing that came before
/// waits; otherwise once the state is let go, after what came before. A signal can come while
/// the state is held (the app's closure, run in a frame, moving GTK's focus, sending the area
/// an event or drawing it): taking the state then would panic in a GTK handler, which aborts.
/// What waits is handled when the frame ends, or soon after (`drain`).
fn when_free(area: &gtk::DrawingArea, shared: &Rc<Shared>, f: impl FnOnce(&gtk::DrawingArea, &Rc<Shared>) + 'static) {
    let held = shared.state.try_borrow_mut().is_err();
    // (While what waited is handled, a signal one of them sets off is part of it: handled now)
    let behind = !shared.draining.get() && !shared.later.borrow().is_empty();
    if !held && !behind {
        f(area, shared);
        return;
    }
    shared.later.borrow_mut().push_back(Box::new(f));
    area.queue_draw();
    if !shared.drain_asked.replace(true) {
        let (weak, area) = (Rc::downgrade(shared), area.downgrade());
        glib::idle_add_local_once(move || {
            if let (Some(shared), Some(area)) = (weak.upgrade(), area.upgrade()) {
                shared.drain_asked.set(false);
                drain(&area, &shared);
            }
        });
    }
}

/// Handles the signals that waited for the state (`when_free`), in order, while it's free.
/// Those left (the state held again, by a dialog's loop run from the app's closure) wait for
/// the end of the frame holding it.
fn drain(area: &gtk::DrawingArea, shared: &Rc<Shared>) {
    if shared.draining.replace(true) {
        return;
    }
    while shared.state.try_borrow_mut().is_ok() {
        let Some(f) = shared.later.borrow_mut().pop_front() else { break };
        f(area, shared);
    }
    shared.draining.set(false);
}

/// When an event came, on the frames' clock.
fn came(shared: &Shared) -> f64 {
    shared.start.elapsed().as_secs_f64()
}

/// A GDK input event came: handled now, or held behind events waiting for a frame (see
/// `HeldEvents`), in the order they came.
fn gdk_event(area: &gtk::DrawingArea, shared: &Rc<Shared>, event: &gdk::Event, kind: Held) {
    input_event(area, shared, Pending::Event(event.clone(), came(shared)), kind);
}

/// Input came: handled now, or held behind events waiting for a frame (see `HeldEvents`), in
/// the order they came.
fn input_event(area: &gtk::DrawingArea, shared: &Rc<Shared>, item: Pending, kind: Held) {
    when_free(area, shared, move |area, shared| input_now(area, shared, item, kind));
}

fn input_now(area: &gtk::DrawingArea, shared: &Rc<Shared>, item: Pending, kind: Held) {
    let (now, owed) = {
        let mut s = shared.state.borrow_mut();
        let s = &mut *s;
        let owed = s.input.ime_owes();
        (s.held.arrived(&s.input, item, kind), owed)
    };
    if let Some(item) = now {
        handle_pending(area, shared, item);
        answered(area, shared, owed);
    }
    area.queue_draw();
}

/// After input handled now: when the input method owed a key's answer (`owed`, see
/// `GtkInput::ime_owes`) and this was it, what waited behind that key goes on.
fn answered(area: &gtk::DrawingArea, shared: &Rc<Shared>, owed: bool) {
    let done = {
        let s = shared.state.borrow();
        owed && !s.input.ime_owes() && !s.input.ime_now()
    };
    if done {
        release_held(area, shared);
    }
}

/// The input method's signal came: handled now when it's for the key being handed to it or
/// the reset's, else as any other input, in the order it came (see `HeldEvents::ime`).
fn ime_signal(area: &gtk::DrawingArea, shared: &Rc<Shared>, item: Pending) {
    when_free(area, shared, move |area, shared| ime_now(area, shared, item));
}

fn ime_now(area: &gtk::DrawingArea, shared: &Rc<Shared>, item: Pending) {
    let (now, owed) = {
        let mut s = shared.state.borrow_mut();
        let s = &mut *s;
        let owed = s.input.ime_owes();
        (s.held.ime(&s.input, item), owed)
    };
    if let Some(item) = now {
        handle_pending(area, shared, item);
        answered(area, shared, owed);
    }
    area.queue_draw();
}

/// Hands input that may go on now to the UI's input.
fn handle_pending(area: &gtk::DrawingArea, shared: &Rc<Shared>, item: Pending) {
    match item {
        Pending::Event(e, came) => handle(area, shared, &e, came),
        Pending::Access(r) => shared.state.borrow_mut().input.access_request(r),
        Pending::Preedit(text, cursor) => shared.state.borrow_mut().input.preedit(&text, cursor),
        Pending::Commit(text) => shared.state.borrow_mut().input.commit(&text),
        Pending::TabIn(backward) => {
            let mut s = shared.state.borrow_mut();
            let s = &mut *s;
            focus_entered(&mut s.ctx, &mut s.input, backward);
        }
        Pending::LetGo => shared.state.borrow_mut().input.grab_broken(),
        Pending::Moved(dx, dy) => shared.state.borrow_mut().input.widget_moved(dx, dy),
    }
}

/// Handles the events held that may go on now that a frame has run.
fn release_held(area: &gtk::DrawingArea, shared: &Rc<Shared>) {
    loop {
        let next = {
            let mut s = shared.state.borrow_mut();
            let s = &mut *s;
            s.held.next(&s.input)
        };
        let Some(item) = next else { break };
        handle_pending(area, shared, item);
    }
}

/// Turns one of the widget's input events, which came at `came` seconds on the frames' clock,
/// into the UI's input.
fn handle(area: &gtk::DrawingArea, shared: &Rc<Shared>, e: &gdk::Event, came: f64) {
    if let Some(e) = e.downcast_ref::<gdk::EventMotion>() {
        let (x, y) = e.position();
        let mut s = shared.state.borrow_mut();
        s.input.pointer_moved(x, y);
        s.input.set_modifiers(e.state().bits());
        s.input.buttons_in_state(e.state().bits());
    } else if let Some(e) = e.downcast_ref::<gdk::EventGrabBroken>() {
        if !e.is_keyboard() {
            shared.state.borrow_mut().input.grab_broken();
        }
    } else if let Some(e) = e.downcast_ref::<gdk::EventCrossing>() {
        let mut s = shared.state.borrow_mut();
        if e.event_type() == gdk::EventType::EnterNotify {
            let (x, y) = e.position();
            s.input.pointer_moved(x, y);
        } else {
            s.input.pointer_left();
        }
    } else if let Some(e) = e.downcast_ref::<gdk::EventButton>() {
        let (x, y) = e.position();
        let down = e.event_type() == gdk::EventType::ButtonPress;
        // A press held behind a Tab that took focus away brings it back, as it would have
        if down && !area.has_focus() {
            area.grab_focus();
        }
        let mut s = shared.state.borrow_mut();
        s.input.pointer_moved(x, y);
        if down {
            s.input.set_modifiers(e.state().bits());
        }
        // (Timed by when it came, not when a frame takes it, for double clicks)
        s.input.button_timed(e.button(), down, came);
    } else if let Some(e) = e.downcast_ref::<gdk::EventScroll>() {
        let scroll = match e.direction() {
            gdk::ScrollDirection::Up => Scroll::Up,
            gdk::ScrollDirection::Down => Scroll::Down,
            gdk::ScrollDirection::Left => Scroll::Left,
            gdk::ScrollDirection::Right => Scroll::Right,
            _ => {
                let (dx, dy) = e.delta();
                Scroll::Smooth { dx, dy }
            }
        };
        let mut s = shared.state.borrow_mut();
        s.input.set_modifiers(e.state().bits());
        s.input.scroll(scroll);
    } else if let Some(e) = e.downcast_ref::<gdk::EventKey>() {
        if e.event_type() == gdk::EventType::KeyPress {
            key_pressed(shared, e);
        } else {
            let ime_on = {
                let mut s = shared.state.borrow_mut();
                s.input.key_released(*e.keyval(), e.state().bits());
                s.ime.is_on()
            };
            // Some input methods (IBus) want releases too
            if ime_on {
                shared.im.filter_keypress(e);
            }
        }
    } else if let Some(e) = e.downcast_ref::<gdk::EventFocus>() {
        if e.is_in() {
            let ime_on = shared.state.borrow().ime.is_on();
            if ime_on && area.has_focus() {
                shared.im.focus_in();
            }
        } else {
            shared.im.focus_out();
            shared.state.borrow_mut().input.focus_lost();
        }
    }
}

/// A key press, through the input method of the text field focused now (if one is).
fn key_pressed(shared: &Rc<Shared>, e: &gdk::EventKey) {
    let (keyval, keycode, bits) = (*e.keyval(), e.hardware_keycode(), e.state().bits());
    let (mark, ime_on) = {
        let mut s = shared.state.borrow_mut();
        (s.input.key_pressed(keyval, keycode, bits), s.ime.is_on())
    };
    let shortcut = convert::is_shortcut(convert::modifiers(convert::state_after_key(keyval, bits, true)));
    // The input method's signals come back into the state, so it's let go meanwhile.
    // Shortcuts never go to it.
    let taken = ime_on && !shortcut && shared.im.filter_keypress(e);
    shared.state.borrow_mut().input.key_filtered(mark, taken, e.keyval().to_unicode());
}

fn connect_pointer(area: &gtk::DrawingArea, shared: &Rc<Shared>) {
    // Placed elsewhere in its window (a drawer sized by its own edge grows from the side it's
    // dragged by): the pointer, which stayed, is elsewhere in the widget's points
    area.connect_size_allocate({
        let shared = shared.clone();
        move |area, _| {
            let Some(at) = area.toplevel().and_then(|top| area.translate_coordinates(&top, 0, 0)) else { return };
            if let Some(was) = shared.placed.replace(Some(at)).filter(|was| *was != at) {
                let moved = Pending::Moved(f64::from(at.0 - was.0), f64::from(at.1 - was.1));
                input_event(area, &shared, moved, Held::Other);
            }
        }
    });
    area.connect_motion_notify_event({
        let shared = shared.clone();
        move |area, e| {
            gdk_event(area, &shared, e, Held::Other);
            glib::Propagation::Proceed
        }
    });
    area.connect_enter_notify_event({
        let shared = shared.clone();
        move |area, e| {
            gdk_event(area, &shared, e, Held::Other);
            glib::Propagation::Proceed
        }
    });
    area.connect_leave_notify_event({
        let shared = shared.clone();
        move |area, e| {
            gdk_event(area, &shared, e, Held::Other);
            glib::Propagation::Proceed
        }
    });
    area.connect_button_press_event({
        let shared = shared.clone();
        move |area, e| {
            // GTK follows a double click's second press with a press event of its own (and a
            // triple's third): Fabric UI counts clicks from the ordinary presses
            if e.event_type() != gdk::EventType::ButtonPress {
                return glib::Propagation::Stop;
            }
            if !area.has_focus() {
                area.grab_focus();
            }
            // Every press reaches the input (Alt held for a middle click isn't tapped alone), but
            // buttons Fabric UI doesn't use go on to GTK
            gdk_event(area, &shared, e, Held::Press);
            if convert::used_button(e.button()).is_none() {
                return glib::Propagation::Proceed;
            }
            glib::Propagation::Stop
        }
    });
    area.connect_button_release_event({
        let shared = shared.clone();
        move |area, e| {
            if convert::used_button(e.button()).is_none() {
                return glib::Propagation::Proceed;
            }
            gdk_event(area, &shared, e, Held::Other);
            glib::Propagation::Stop
        }
    });
    area.connect_scroll_event({
        let shared = shared.clone();
        move |area, e| {
            gdk_event(area, &shared, e, Held::Other);
            glib::Propagation::Stop
        }
    });
    // Another window or a popup took the pointer while a button was held here: its release goes
    // there. (A pointer grab only: a keyboard one says nothing of the buttons.)
    area.connect_grab_broken_event({
        let shared = shared.clone();
        move |area, e| {
            let (e, came) = ((**e).clone(), came(&shared));
            when_free(area, &shared, move |area, shared| {
                // (A keyboard grab's keys down are let go where it went: as they come, ahead of
                // any key held behind it)
                shared.state.borrow_mut().held.grab_broken(e.downcast_ref::<gdk::EventGrabBroken>().is_some_and(|g| g.is_keyboard()));
                input_now(area, shared, Pending::Event(e, came), Held::Other);
            });
            glib::Propagation::Proceed
        }
    });
    // A GTK grab elsewhere in the app (a modal dialog, a menu) shadows the widget: a button held
    // here is let go there, and the keys down (their releases go there, with focus still here:
    // a press of one after isn't a repeat). Once the main loop is back for the buttons, as the
    // app may open one while a frame runs
    area.connect_grab_notify({
        let shared = Rc::downgrade(shared);
        move |area, was_grabbed| {
            if let Some(shared) = shared.upgrade() {
                match shared.state.try_borrow_mut() {
                    Ok(mut s) => s.held.grab_notify(!was_grabbed),
                    Err(_) => shared.keys_lost.set(shared.keys_lost.get() || !was_grabbed),
                }
            }
            if was_grabbed {
                return;
            }
            let (shared, area) = (shared.clone(), area.downgrade());
            glib::idle_add_local_once(move || {
                if let (Some(shared), Some(area)) = (shared.upgrade(), area.upgrade()) {
                    // (In order: after a press held behind keys)
                    input_event(&area, &shared, Pending::LetGo, Held::Other);
                }
            });
        }
    });
}

/// What key event `e` is (see `HeldEvents::key` and `GtkInput::put_back`), after any grab that shadowed the widget
/// while a frame ran has let the keys down go.
fn held_key(shared: &Shared, e: &gdk::EventKey, down: bool) -> Held {
    let mut s = shared.state.borrow_mut();
    let s = &mut *s;
    if shared.keys_lost.take() {
        s.held.grab_notify(true);
    }
    let kind = s.held.key(*e.keyval(), e.hardware_keycode(), e.state().bits(), down);
    // (The key the input method owes, put back: see `GtkInput::ime_owes`)
    s.input.put_back(e.hardware_keycode(), kind)
}

/// A key went down or up: told apart (`held_key`) and handled in the order it came.
fn key_event(area: &gtk::DrawingArea, shared: &Rc<Shared>, e: &gdk::EventKey, down: bool) {
    let (e, came) = (e.clone(), came(shared));
    when_free(area, shared, move |area, shared| {
        let kind = held_key(shared, &e, down);
        input_now(area, shared, Pending::Event((*e).clone(), came), kind);
    });
}

fn connect_keys(area: &gtk::DrawingArea, shared: &Rc<Shared>) {
    area.connect_key_press_event({
        let shared = shared.clone();
        move |area, e| {
            // A key pressed after a Tab or a click waiting for a frame is held until that frame
            // has run: it's for the input method of the field focused then, not now. A repeat
            // is dropped while one of the same key is held (see `HeldEvents`)
            key_event(area, &shared, e, true);
            // Every key is the UI's, Tab included: Fabric UI moves focus itself, and hands it
            // back to GTK past its first or last widget (`FrameOutput::tab_out`)
            glib::Propagation::Stop
        }
    });
    area.connect_key_release_event({
        let shared = shared.clone();
        move |area, e| {
            key_event(area, &shared, e, false);
            glib::Propagation::Stop
        }
    });
    // GTK moving keyboard focus through its widgets (Tab from the widget before, or after)
    area.connect_focus({
        let shared = shared.clone();
        move |area, direction| {
            // Focus here already moves on: Fabric UI has handed it back
            if area.has_focus() {
                return glib::Propagation::Proceed;
            }
            let backward = match direction {
                gtk::DirectionType::TabForward => false,
                gtk::DirectionType::TabBackward => true,
                _ => {
                    area.grab_focus();
                    return glib::Propagation::Stop;
                }
            };
            // Nothing in the UI to stop at: passed over (GTK's own handler would take focus).
            // (As the last frame had it: one may be running)
            if !shared.tab_stops.get() {
                area.stop_signal_emission_by_name("focus");
                return glib::Propagation::Proceed;
            }
            // (In order: after a press, and the keys after it, held while focus was away)
            input_event(area, &shared, Pending::TabIn(backward), Held::Other);
            area.grab_focus();
            glib::Propagation::Stop
        }
    });
    area.connect_focus_in_event({
        let shared = shared.clone();
        move |area, e| {
            gdk_event(area, &shared, e, Held::Other);
            glib::Propagation::Proceed
        }
    });
    area.connect_focus_out_event({
        let shared = shared.clone();
        move |area, e| {
            let (e, came) = ((**e).clone(), came(&shared));
            when_free(area, &shared, move |area, shared| {
                // The keys down are let go elsewhere: a press of one when focus is back is no
                // repeat
                shared.state.borrow_mut().held.keys_up();
                input_now(area, shared, Pending::Event(e, came), Held::Other);
            });
            glib::Propagation::Proceed
        }
    });
}

/// The input method lives in `Shared`, so its handlers hold `Shared` and the widget weakly.
fn connect_input_method(area: &gtk::DrawingArea, shared: &Rc<Shared>) {
    let im = &shared.im;
    area.connect_realize({
        let shared = Rc::downgrade(shared);
        move |area| {
            if let Some(shared) = shared.upgrade() {
                shared.im.set_client_window(area.window().as_ref());
            }
        }
    });
    area.connect_unrealize({
        let shared = Rc::downgrade(shared);
        move |_| {
            if let Some(shared) = shared.upgrade() {
                shared.im.set_client_window(None);
            }
        }
    });
    let weak = || (Rc::downgrade(shared), area.downgrade());
    im.connect_commit({
        let (shared, area) = weak();
        move |_, text| {
            if let (Some(shared), Some(area)) = (shared.upgrade(), area.upgrade()) {
                ime_signal(&area, &shared, Pending::Commit(text.to_string()));
            }
        }
    });
    im.connect_preedit_changed({
        let (shared, area) = weak();
        move |im| {
            if let (Some(shared), Some(area)) = (shared.upgrade(), area.upgrade()) {
                let (text, _, cursor) = im.preedit_string();
                ime_signal(&area, &shared, Pending::Preedit(text.to_string(), cursor));
            }
        }
    });
    im.connect_preedit_end({
        let (shared, area) = weak();
        move |_| {
            if let (Some(shared), Some(area)) = (shared.upgrade(), area.upgrade()) {
                ime_signal(&area, &shared, Pending::Preedit(String::new(), 0));
            }
        }
    });
}

/// Resets the input method, dropping what it types or composes while it does (some type what
/// they were composing): focus has left the field that was for.
fn reset_ime(shared: &Rc<Shared>) {
    shared.state.borrow_mut().input.ime_resetting(true);
    shared.im.reset();
    shared.state.borrow_mut().input.ime_resetting(false);
}

/// Keys held for the widget that was focused when they were typed, which GTK's focus has left:
/// the window gets them again, soon, not from this draw, and before any newer event.
fn to_window(keys: Vec<Pending>) {
    if keys.is_empty() {
        return;
    }
    // (Only GDK's events are keys)
    let mut keys = keys.into_iter().filter_map(|p| match p {
        Pending::Event(e, _) => Some(e),
        _ => None,
    });
    glib::idle_add_local_full(glib::Priority::HIGH, move || {
        for mut e in keys.by_ref() {
            gtk::main_do_event(&mut e);
        }
        glib::ControlFlow::Break
    });
}

/// Does what a frame asked, with the state let go.
fn apply(area: &gtk::DrawingArea, shared: &Rc<Shared>, asks: Asks) {
    if let Some(c) = asks.cursor
        && let Some(window) = area.window()
    {
        let cursor = gdk::Cursor::from_name(&area.display(), convert::cursor_name(c));
        window.set_cursor(cursor.as_ref());
    }
    // A screen reader moved focus into the UI: keys go there now, as after a click
    if asks.grab_focus && !area.has_focus() {
        area.grab_focus();
    }
    // Before the events held for the field focused now are handled
    match asks.ime_change {
        ImeChange::On if area.has_focus() => shared.im.focus_in(),
        ImeChange::Off => {
            reset_ime(shared);
            shared.im.focus_out();
        }
        // Straight from one text field to another: what was composed in one isn't the other's
        ImeChange::Moved => reset_ime(shared),
        _ => {}
    }
    if let Some([x, y, w, h]) = asks.ime_area {
        shared.im.set_cursor_location(&gdk::Rectangle::new(x, y, w, h));
    }
    if let Some(text) = &asks.copied {
        gtk::Clipboard::get(&gdk::SELECTION_CLIPBOARD).set_text(text);
    }
    if let Some((id, asked_for)) = asks.paste_for {
        // The text comes later, and is dropped if focus has moved on by then. Input after the
        // shortcut waits for it, for a while at most
        let weak = || (Rc::downgrade(shared), area.downgrade());
        let (shared, area) = weak();
        gtk::Clipboard::get(&gdk::SELECTION_CLIPBOARD).request_text(move |_, text| {
            if let (Some(shared), Some(area)) = (shared.upgrade(), area.upgrade()) {
                let text = text.map(|t| t.to_string());
                when_free(&area, &shared, move |area, shared| {
                    let mut s = shared.state.borrow_mut();
                    let focused = s.ctx.focused();
                    if s.input.paste_reply(id, Some(asked_for), focused, text) {
                        drop(s);
                        area.queue_draw();
                    }
                });
            }
        });
        let (shared, area) = weak();
        glib::timeout_add_local_once(PASTE_WAIT, move || {
            if let (Some(shared), Some(area)) = (shared.upgrade(), area.upgrade()) {
                when_free(&area, &shared, move |area, shared| {
                    let gave_up = shared.state.borrow_mut().input.paste_reply(id, None, None, None);
                    if gave_up {
                        area.queue_draw();
                    }
                });
            }
        });
    }
    // Tab went past the UI's first or last widget: GTK moves focus on from here (not when a
    // click after the Tab brings it back, see `GtkInput::tab_out`)
    if let Some(way) = asks.tab_out {
        area.emit_move_focus(match way {
            TabOut::Forward => gtk::DirectionType::TabForward,
            TabOut::Backward => gtk::DirectionType::TabBackward,
        });
        // Keys typed after the Tab are the widget's focused now: the window gets them again
        if !area.has_focus() {
            let keys = shared.state.borrow_mut().held.focus_left();
            to_window(keys);
        }
    }
    // A screen reader's Focus or Click those keys stopped at, which didn't bring focus back:
    // the keys after it are the widget's focused now too
    let keys = {
        let mut s = shared.state.borrow_mut();
        let s = &mut *s;
        s.held.after_frame(&s.input, area.has_focus())
    };
    to_window(keys);
    // Events held for the field focused after this frame go on, now its input method is set
    release_held(area, shared);
    // Events waiting for a frame of their own (after a Tab) need one
    if asks.repaint || shared.state.borrow().input.has_events() {
        repaint_soon(area, shared);
    }
    // Glyphs left out for want of room are tried again in a while, with nothing else happening
    repaint_later(area, shared, asks.output.repaint_delay());
    let handler = shared.output_handler.borrow_mut().take();
    if let Some(mut f) = handler {
        f(&asks.output);
        // Kept unless the handler set a new one meanwhile
        shared.output_handler.borrow_mut().get_or_insert(f);
    }
}

impl State {
    /// Runs a frame at the widget's size and scale, and paints it with `cr`.
    fn frame(&mut self, area: &gtk::DrawingArea, cr: &cairo::Context) -> Asks {
        let began = Instant::now();
        let scale = area.scale_factor().max(1);
        let size = vec2(area.allocated_width().max(1) as f32, area.allocated_height().max(1) as f32);
        let pixels = [(size.x as i32 * scale) as u32, (size.y as i32 * scale) as u32];
        self.ctx.set_pixels_per_point(scale as f32);
        let input = self.input.take(self.start.elapsed().as_secs_f64());
        let app = &mut self.app;
        let out = self.ctx.run(input, Rect::from_min_size(Vec2::ZERO, size), |ui| app(ui));
        let clear = self.clear.unwrap_or(self.ctx.theme.panel_bg);
        self.renderer.set_size(pixels);
        match self.renderer.render(&mut self.ctx.fonts, &out, scale as f32, clear) {
            Ok(image) => {
                if let Some(surface) = fill_surface(self.surface.take(), image, pixels, scale) {
                    let _ = cr.set_source_surface(&surface, 0.0, 0.0);
                    let _ = cr.paint();
                    self.surface = Some(surface);
                }
                self.last_error = None;
            }
            Err(e) => {
                if self.last_error.is_none() {
                    eprintln!("fabric_gtk: a frame couldn't be drawn: {e}");
                }
                self.last_error = Some(e);
            }
        }
        let cursor = (self.cursor != Some(out.cursor)).then_some(out.cursor);
        self.cursor = Some(out.cursor);
        // (After a Tab, the widget focused is already the next one, though the frame drew the
        // caret of the one before)
        let ime_change = self.ime.frame(out.ime.is_some(), self.ctx.focused());
        // Before `apply` resets the input method
        self.input.ime_changed(ime_change);
        let paste_for = paste_for(&mut self.input, self.ctx.focused(), &out);
        let grab_focus = self.input.takes_focus(self.ctx.focused());
        let tab_out = self.input.tab_out(out.tab_out);
        self.last_ms = began.elapsed().as_secs_f64() * 1000.0;
        Asks {
            cursor,
            grab_focus,
            tab_out,
            ime_change,
            ime_area: out.ime.map(|i| convert::ime_area(i.rect)),
            copied: out.copied_text.clone(),
            paste_for,
            repaint: out.needs_repaint,
            output: out,
        }
    }
}

/// After the frame `out`: the clipboard is asked for the widget `focused` after the paste
/// shortcut. With none, or when it took the shortcut as a key (a terminal's plain Ctrl+V,
/// `FrameOutput::paste_is_key`), nothing is pasted and the input waiting after it goes on.
fn paste_for(input: &mut GtkInput, focused: Option<Id>, out: &FrameOutput) -> Option<(PasteId, Id)> {
    let id = input.wants_paste()?;
    match focused.filter(|_| !out.paste_is_key) {
        Some(f) => Some((id, f)),
        None => {
            input.paste_reply(id, None, None, None);
            None
        }
    }
}

/// Copies an image (BGRA rows with no gaps) into a cairo surface, reusing `old` when it's the
/// same size and nothing else holds it.
fn fill_surface(old: Option<cairo::ImageSurface>, image: &[u8], pixels: [u32; 2], scale: i32) -> Option<cairo::ImageSurface> {
    let (w, h) = (pixels[0] as i32, pixels[1] as i32);
    let mut surface = match old {
        Some(s) if s.width() == w && s.height() == h => s,
        _ => cairo::ImageSurface::create(cairo::Format::ARgb32, w, h).ok()?,
    };
    let stride = surface.stride() as usize;
    let row = pixels[0] as usize * 4;
    let copied = match surface.data() {
        Ok(mut data) => {
            copy_rows(image, row, &mut data, stride);
            true
        }
        // Still held by the last frame's cairo context: draw into a new one
        Err(_) => false,
    };
    if !copied {
        surface = cairo::ImageSurface::create(cairo::Format::ARgb32, w, h).ok()?;
        let mut data = surface.data().ok()?;
        copy_rows(image, row, &mut data, stride);
    }
    surface.set_device_scale(scale as f64, scale as f64);
    Some(surface)
}

/// Copies rows `row` bytes long with no gaps into rows `stride` apart.
fn copy_rows(from: &[u8], row: usize, to: &mut [u8], stride: usize) {
    if stride == row {
        let n = from.len().min(to.len());
        to[..n].copy_from_slice(&from[..n]);
        return;
    }
    for (src, dst) in from.chunks_exact(row).zip(to.chunks_mut(stride)) {
        dst[..row].copy_from_slice(src);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The clipboard is asked for after the paste shortcut, for the widget focused, but not when
    /// that widget took the shortcut as a key (a terminal's Ctrl+V went to its program and the
    /// clipboard was pasted after it too), nor with nothing focused: input then goes on at once.
    #[test]
    fn the_clipboard_is_asked_for_after_the_paste_shortcut_unless_it_was_a_key() {
        use fabric_ui::InputEvent;
        use crate::convert::mask;
        let ctrl_v = |g: &mut GtkInput| {
            g.key_pressed(0xffe3, 37, 0);
            let mark = g.key_pressed(b'v' as u32, 55, mask::CONTROL);
            g.key_filtered(mark, false, Some('v'));
            g.key_released(0xffe3, mask::CONTROL);
            g.take(1.0);
        };
        let field = Id::new("field");
        let pasting = FrameOutput::default();
        let a_key = FrameOutput { paste_is_key: true, ..Default::default() };
        let mut g = GtkInput::new();
        ctrl_v(&mut g);
        assert!(paste_for(&mut g, Some(field), &pasting).is_some_and(|(_, f)| f == field), "asked for the field");
        let mut g = GtkInput::new();
        ctrl_v(&mut g);
        assert_eq!(paste_for(&mut g, Some(field), &a_key), None, "taken as a key: not asked for");
        assert!(g.wants_paste().is_none());
        // (Given up: what was typed after it comes at once, with nothing pasted)
        let mark = g.key_pressed(b'x' as u32, 53, 0);
        g.key_filtered(mark, false, Some('x'));
        assert_eq!(g.take(1.1).events, vec![InputEvent::Key(fabric_ui::Key::X), InputEvent::Text("x".into())]);
        let mut g = GtkInput::new();
        ctrl_v(&mut g);
        assert_eq!(paste_for(&mut g, None, &pasting), None, "nothing focused");
        assert!(g.wants_paste().is_none());
    }

    #[test]
    fn rows_are_copied_into_a_wider_stride() {
        let from = [1, 2, 3, 4, 5, 6, 7, 8];
        let mut to = [0u8; 12];
        copy_rows(&from, 4, &mut to, 6);
        assert_eq!(to, [1, 2, 3, 4, 0, 0, 5, 6, 7, 8, 0, 0]);
        let mut same = [0u8; 8];
        copy_rows(&from, 4, &mut same, 4);
        assert_eq!(same, from);
    }
}
