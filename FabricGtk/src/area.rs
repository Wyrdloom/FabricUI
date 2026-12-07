//! `FabricArea`: a GTK drawing area showing a Fabric UI. Each frame is drawn with wgpu and
//! presented on a Wayland subsurface of the area's own (`present`), or read back into an image
//! cairo paints, and the widget's pointer, key, scroll, focus and input method signals become the
//! next frame's `UiInput`.

use crate::convert::{self, Scroll};
use crate::gpu::Gpu;
use crate::input::{GtkInput, Held, HeldEvents, focus_entered};
use crate::present::{Missed, Presenter};
use crate::wayland::{self, CallbackListener, Subsurface, Wayland};
use fabric_ui::{Color, Context, CursorIcon, FrameOutput, Id, ImageFormat, ImeChange, ImeFocus, OffscreenError, OffscreenRenderer, PasteId, PopupOutput, Rect, TabOut, Ui, Vec2, vec2};
use gtk::prelude::*;
use gtk::glib::translate::ToGlibPtr;
use gtk::{cairo, gdk, glib};
use std::cell::{Cell, RefCell, RefMut};
use std::collections::{HashMap, VecDeque};
use std::rc::{Rc, Weak};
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
    /// A GDK pointer event on the widget showing popup `id` (`FabricArea::show_popups_over`), in
    /// that widget's points, and when it came.
    Popup(Id, gdk::Event, f64),
    /// A press elsewhere in the window while popups are shown over it: at this place in the
    /// area's points (outside it), when it came. It closes them, as a press outside does.
    PressedElsewhere(f64, f64, f64),
    /// Files from another app let go at this place in the widget (`GtkInput::files_dropped`).
    Dropped(Vec<std::path::PathBuf>, f64, f64),
}

/// The widget-name of the layer each area's popups are placed in (`FabricArea::show_popups_over`):
/// one area's layer is kept above the overlay's other children, but for other areas' layers.
const POPUP_LAYER: &str = "fabric-popups";

/// Where an area's popups are shown (`FabricArea::show_popups_over`).
struct Popups {
    overlay: gtk::Overlay,
    /// The overlay's layer the popups' widgets are placed in, which passes input through where
    /// there's none.
    layer: gtk::Fixed,
    /// Sees every press in the overlay first, to close the popups on one elsewhere.
    _press: gtk::GestureMultiPress,
    /// The popups shown now, bottom to top.
    shown: Vec<Shown>,
}

/// One popup's own widget.
struct Shown {
    id: Id,
    widget: gtk::DrawingArea,
    /// What it paints: the popup as the area's last frame drew it.
    image: Rc<RefCell<Option<cairo::ImageSurface>>>,
    /// Where it's placed in the overlay, and its size, in points.
    at: gdk::Rectangle,
    /// Its top left in the overlay as the last frame drew it, in points (`at`, unrounded): what the
    /// UI takes the pointer on it from (`UiInput::popup_pointer`).
    drawn: Vec2,
    /// Whether it takes input: not while it fades out once closed, when presses go through it
    /// to what's under it (see `set_takes_input`).
    input: Rc<Cell<bool>>,
}

/// A popup a frame drew on its own, for its widget (see `sync_popups`).
struct Drawn {
    id: Id,
    /// In the area's points.
    rect: Rect,
    image: Option<cairo::ImageSurface>,
    /// It's open: closed, it's only drawn while it fades out, taking no input.
    open: bool,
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
    /// The last frame had input that may have changed what the app shows (`had_input`).
    had_input: bool,
    /// Draws the popups shown in widgets of their own (`FabricArea::show_popups_over`), one
    /// after the other, on the area's device.
    popup_renderer: Option<OffscreenRenderer>,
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
    /// The popups drawn on their own, bottom to top (`FabricArea::show_popups_over`).
    popups: Vec<Drawn>,
    output: FrameOutput,
    /// Where the frame drew, in the area's points.
    drawn: Option<Rect>,
    /// The frame's size in pixels and scale, and what it's drawn over.
    pixels: [u32; 2],
    scale: i32,
    clear: Color,
}

/// Where a frame goes.
enum Paint<'a> {
    /// Read back and painted by cairo with this context.
    Cairo(&'a cairo::Context),
    /// Presented on the area's surface once the frame's output is handled (`present`).
    Surface,
}

/// Which of GTK's draws or the compositor's frame callbacks drew a frame on the area's surface.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum By {
    /// GTK's draw of the area: presented with the window's commit.
    Gtk,
    /// Paced by the compositor: presented at once, unless the frame's output handler sized the
    /// area otherwise, when GTK's draw at the new size presents the frame instead.
    Paced,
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
    /// Whether the last frame had input (`FabricArea::last_frame_had_input`).
    had_input: Cell<bool>,
    last_error: RefCell<Option<OffscreenError>>,
    /// Where GTK last placed the widget in its window (see `Pending::Moved`).
    placed: Cell<Option<(i32, i32)>>,
    /// Where popups are shown, when outside the area (`FabricArea::show_popups_over`).
    popups: RefCell<Option<Popups>>,
    /// The cursor the UI last asked for, for popups' widgets shown after.
    cursor: Cell<Option<CursorIcon>>,
    /// The widget, for what's done without one at hand (a frame callback's `done`).
    widget: glib::WeakRef<gtk::DrawingArea>,
    /// The GPU the area draws with, when it can present on a surface with it (not `with_device`'s).
    gpu: Option<Gpu>,
    /// How frames reach the screen.
    mode: Cell<Mode>,
    /// The surface frames are presented on (`Mode::Surface`).
    presenter: RefCell<Option<Presenter>>,
    /// A frame is wanted: drawn on the next frame callback, or by GTK's next draw of the area.
    wanted: Cell<bool>,
    /// An idle callback is asked for to draw it.
    idle_asked: Cell<bool>,
    /// A frame for the surface is running, not yet presented: a frame asked for meanwhile waits
    /// for its frame callback.
    in_frame: Cell<bool>,
    /// The frames presented, by which and at what width in pixels, for tests.
    #[cfg(test)]
    presented: RefCell<Vec<(By, u32)>>,
    /// The frame callback of the last frame presented, until the compositor answers it.
    callback: RefCell<Option<Callback>>,
    /// Gives up on that callback after a while (the window hidden: no answer comes), with
    /// Mailbox.
    callback_timer: RefCell<Option<glib::SourceId>>,
    /// The window's frame clock's after-paint handler (`after_paint`).
    clock: RefCell<Option<(gdk::FrameClock, glib::SignalHandlerId)>>,
    /// The subsurface is in sync mode for a frame GTK's draw presented: back to desync once the
    /// window has committed.
    desync_after_paint: Cell<bool>,
    /// Hidden at this frame of the window's clock: the subsurface goes once a frame after it has
    /// painted the window where the area was.
    teardown_after: Cell<Option<i64>>,
    /// Its clear colour is see-through (`FabricArea::set_clear_color`): GTK leaves clear only
    /// where its frames draw, so what GTK draws under the rest (a web view) still shows.
    see_through: Cell<bool>,
    /// Where the last frame drew, in the area's points (None: nothing).
    drawn: Cell<Option<Rect>>,
    /// Where GTK last left the window clear for the area, when see-through.
    cleared: Cell<Option<Rect>>,
}

/// How an area's frames reach the screen.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Mode {
    /// Not known yet: tried when GTK next draws the area (its window shown).
    Untried,
    /// Presented with the GPU on a subsurface (`present`).
    Surface,
    /// Read back and painted by cairo in GTK's draw: where there's no Wayland, no surface the GPU
    /// presents on, or `FABRIC_GTK_PRESENT=cairo`.
    Cairo,
}

/// A frame callback waiting for the compositor's `done`.
struct Callback {
    wl: Rc<Wayland>,
    proxy: *mut wayland::Proxy,
    /// The listener's data: the area's `Shared`, weakly.
    data: *mut Weak<Shared>,
}

impl Callback {
    /// Not wanted any more: the proxy and its data go.
    fn cancel(self) {
        Subsurface::destroy_callback(&self.wl, self.proxy);
        // SAFETY: made by `Box::into_raw` in `before_commit`, and the listener never runs now
        drop(unsafe { Box::from_raw(self.data) });
    }
}

/// A GTK widget showing a Fabric UI. `app` describes the UI each frame, as the closure given to
/// `Context::run` does. It runs while the area draws: GTK signals it sets off (moving GTK's
/// focus, sending the area an event, drawing it, running a dialog) and the area's own methods
/// it calls wait for the frame to end, and then go on in order, except `context` and
/// `renderer`, which panic there (the frame holds them).
///
/// Frames are drawn after any input, and each refresh while the UI animates
/// (`FrameOutput::needs_repaint`): on Wayland when the compositor is ready for the area's next one
/// (or with GTK's draw of the widget, when it's sized or placed otherwise, so the two change
/// together), elsewhere when GTK draws the widget. Text copied in the UI goes to the clipboard, and
/// Ctrl+V pastes from it. Tab moves through the UI's widgets, and past the first or last on to
/// the window's other widgets (`Context::tab_wraps` is off; turn it on to keep Tab in the UI).
/// Cheap to clone: clones share the widget.
#[derive(Clone)]
pub struct FabricArea {
    area: gtk::DrawingArea,
    shared: Rc<Shared>,
}

/// A `FabricArea` held without keeping it (`FabricArea::downgrade`): for its own handlers.
#[derive(Clone)]
pub struct WeakFabricArea {
    area: glib::WeakRef<gtk::DrawingArea>,
    shared: Weak<Shared>,
}

impl WeakFabricArea {
    /// The area, while it's there.
    pub fn upgrade(&self) -> Option<FabricArea> {
        Some(FabricArea { area: self.area.upgrade()?, shared: self.shared.upgrade()? })
    }
}

impl FabricArea {
    /// The area held without keeping it, for its own handlers (`on_output`), which holding it
    /// would keep alive for ever.
    pub fn downgrade(&self) -> WeakFabricArea {
        WeakFabricArea { area: self.area.downgrade(), shared: Rc::downgrade(&self.shared) }
    }

    /// An area drawing with the GPU this thread's areas share (`Gpu::shared`), presenting its
    /// frames with it where it can. Call `gtk::init` first.
    pub fn new(app: impl FnMut(&mut Ui) + 'static) -> Result<FabricArea, OffscreenError> {
        Ok(FabricArea::with_gpu(&Gpu::shared()?, app))
    }

    /// An area drawing with `gpu`. On Wayland its frames are presented with it, straight from
    /// the GPU on a surface of the area's own under the window's, at the monitor's rate; elsewhere
    /// they're read back and painted by cairo.
    pub fn with_gpu(gpu: &Gpu, app: impl FnMut(&mut Ui) + 'static) -> FabricArea {
        FabricArea::make(&gpu.device, &gpu.queue, Some(gpu.clone()), app)
    }

    /// An area drawing with the app's device (to share textures with its other drawing). Its
    /// frames are read back and painted by cairo: a surface to present on needs the instance
    /// that made the device too (`with_gpu`).
    pub fn with_device(device: &wgpu::Device, queue: &wgpu::Queue, app: impl FnMut(&mut Ui) + 'static) -> FabricArea {
        FabricArea::make(device, queue, None, app)
    }

    fn make(device: &wgpu::Device, queue: &wgpu::Queue, gpu: Option<Gpu>, app: impl FnMut(&mut Ui) + 'static) -> FabricArea {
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
            had_input: false,
            popup_renderer: None,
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
            had_input: Cell::new(false),
            last_error: RefCell::new(None),
            placed: Cell::new(None),
            popups: RefCell::new(None),
            cursor: Cell::new(None),
            widget: area.downgrade(),
            mode: Cell::new(if gpu.is_some() && std::env::var("FABRIC_GTK_PRESENT").as_deref() != Ok("cairo") { Mode::Untried } else { Mode::Cairo }),
            gpu,
            presenter: RefCell::new(None),
            wanted: Cell::new(false),
            idle_asked: Cell::new(false),
            in_frame: Cell::new(false),
            #[cfg(test)]
            presented: RefCell::new(Vec::new()),
            callback: RefCell::new(None),
            callback_timer: RefCell::new(None),
            clock: RefCell::new(None),
            desync_after_paint: Cell::new(false),
            teardown_after: Cell::new(None),
            see_through: Cell::new(false),
            drawn: Cell::new(None),
            cleared: Cell::new(None),
        });
        connect_draw(&area, &shared);
        connect_presenting(&area, &shared);
        connect_pointer(&area, &shared);
        connect_keys(&area, &shared);
        connect_input_method(&area, &shared);
        connect_popups(&area, &shared);
        connect_drops(&area, &shared);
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
            shared.see_through.set(clear.is_some_and(|c| c.0[3] < 1.0));
            // (What GTK leaves clear for it changes: drawn again, as GTK draws it)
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

    /// Asks for a frame: on Wayland drawn when the compositor is next ready for one (at the
    /// monitor's rate however often asked), elsewhere by GTK's next draw of the widget. (Asking
    /// GTK to draw the widget, `widget().queue_draw()`, asks for one too, through GTK's paint.)
    pub fn redraw(&self) {
        request_frame(&self.area, &self.shared);
    }

    /// Whether frames are presented with the GPU on a surface of the area's own (on Wayland,
    /// once GTK has drawn the area), rather than read back and painted by cairo.
    pub fn presents_with_gpu(&self) -> bool {
        self.shared.mode.get() == Mode::Surface
    }

    /// Milliseconds the last frame took: laid out, drawn, and presented (or read back and
    /// painted).
    pub fn last_frame_ms(&self) -> f64 {
        self.shared.last_ms.get()
    }

    /// Whether the last frame had input that may have changed what the app shows: a key, text, a
    /// button pressed or let go, the wheel, files dropped, a screen reader's request. Not the
    /// pointer moving alone, nor a frame drawn for an animation. For an app with several areas
    /// over one state, to draw the others again only after a frame that may have changed it
    /// (one drawing another after each of its frames would draw both without end).
    pub fn last_frame_had_input(&self) -> bool {
        self.shared.had_input.get()
    }

    /// Why the last frame couldn't be drawn, if it couldn't.
    pub fn last_error(&self) -> Option<OffscreenError> {
        self.shared.last_error.borrow().clone()
    }

    /// Shows the UI's popups (dropdown lists, menus, tooltips, pickers, dialogs, toasts) over
    /// `overlay`, anywhere in it, rather than inside the area: for an area that is one part of
    /// a window (a nav beside a page, each an area of its own), whose popups would otherwise be
    /// cut off at its edges. `overlay` holds the area (as its child, or deeper) and covers what
    /// the popups may cover: most often the whole window's content.
    ///
    /// The UI's context draws its popups on their own (`Context::set_separate_popups`) and is
    /// told the overlay's rect as the window's (`Context::set_window_rect`), so popups are placed
    /// and sized in it as they would be with the UI filling the window. Each is shown in a widget
    /// of its own in a layer over the overlay's other children, kept in step with the area's
    /// frames. The pointer, clicks and the wheel there reach that popup's widgets, and a press
    /// there gives the area keyboard focus, so keys typed go to the popup's widget focused (a
    /// list's filter field). A press anywhere else in the overlay closes them, as a press outside
    /// does. Images loaded with `Context::load_image` are drawn in popups; textures registered
    /// with the renderer (`renderer`) aren't.
    ///
    /// None: popups are drawn inside the area again.
    pub fn show_popups_over(&self, overlay: Option<&gtk::Overlay>) {
        let overlay = overlay.cloned();
        when_free(&self.area, &self.shared, move |area, shared| {
            close_popups(shared, true);
            let on = overlay.is_some();
            if let Some(overlay) = overlay {
                let layer = gtk::Fixed::new();
                layer.set_widget_name(POPUP_LAYER);
                overlay.add_overlay(&layer);
                overlay.set_overlay_pass_through(&layer, true);
                layer.show();
                let press = pressed_elsewhere(area, shared, &overlay);
                shared.popups.replace(Some(Popups { overlay, layer, _press: press, shown: Vec::new() }));
            }
            let mut s = shared.state.borrow_mut();
            s.ctx.set_separate_popups(on);
            if !on {
                s.ctx.set_window_rect(None);
                s.popup_renderer = None;
            }
            drop(s);
            request_frame(area, shared);
        });
    }

    /// The widgets showing the UI's open popups now (`show_popups_over`), bottom to top, each
    /// with the popup's id (as `FrameOutput::popups` has it). A popup closed is drawn in its
    /// widget while it fades out, taking no input (presses go through it), and isn't listed.
    pub fn popup_widgets(&self) -> Vec<(Id, gtk::DrawingArea)> {
        self.shared.popups.borrow().as_ref().map(|p| p.shown.iter().filter(|s| s.input.get()).map(|s| (s.id, s.widget.clone())).collect()).unwrap_or_default()
    }
}

/// Watches presses in `overlay` before its children get them: one outside the area and its
/// popups, while they show, is a press elsewhere for the area's UI (see `Pending::PressedElsewhere`).
/// It takes nothing from where it goes.
fn pressed_elsewhere(area: &gtk::DrawingArea, shared: &Rc<Shared>, overlay: &gtk::Overlay) -> gtk::GestureMultiPress {
    let press = gtk::GestureMultiPress::new(overlay);
    press.set_propagation_phase(gtk::PropagationPhase::Capture);
    // (Every button)
    press.set_button(0);
    let (weak, area) = (Rc::downgrade(shared), area.downgrade());
    press.connect_pressed(move |g, _, x, y| {
        let (Some(shared), Some(area)) = (weak.upgrade(), area.upgrade()) else { return };
        let Some(overlay) = g.widget() else { return };
        let inside = {
            let Ok(popups) = shared.popups.try_borrow() else { return };
            let Some(p) = popups.as_ref().filter(|p| !p.shown.is_empty()) else { return };
            let (px, py) = (x.floor() as i32, y.floor() as i32);
            p.shown.iter().filter(|s| s.input.get()).any(|s| px >= s.at.x() && py >= s.at.y() && px < s.at.x() + s.at.width() && py < s.at.y() + s.at.height())
        };
        if inside {
            return;
        }
        let Some((ax, ay)) = area.translate_coordinates(&overlay, 0, 0) else { return };
        let (lx, ly) = (x - f64::from(ax), y - f64::from(ay));
        let in_area = area.is_drawable() && lx >= 0.0 && ly >= 0.0 && lx < f64::from(area.allocated_width()) && ly < f64::from(area.allocated_height());
        if !in_area {
            let came = came(&shared);
            input_event(&area, &shared, Pending::PressedElsewhere(lx, ly, came), Held::Other);
        }
    });
    press
}

/// Takes the popups' widgets away (and the layer, when `layer`, with where they're shown).
fn close_popups(shared: &Rc<Shared>, layer: bool) {
    let mut popups = shared.popups.borrow_mut();
    let Some(p) = popups.as_mut() else { return };
    for s in p.shown.drain(..) {
        if !p.layer.in_destruction() {
            p.layer.remove(&s.widget);
        }
    }
    if layer {
        // (Not from an overlay being destroyed, which takes its children away itself: removing
        // one from it then crashed GTK)
        if p.layer.parent().is_some() && !p.overlay.in_destruction() {
            p.overlay.remove(&p.layer);
        }
        *popups = None;
    }
}

/// The overlay popups are shown over, as the area's points see it: the window, for the UI's
/// context (`Context::set_window_rect`). None when popups are drawn in the area.
fn popup_window(area: &gtk::DrawingArea, shared: &Shared) -> Option<Rect> {
    let popups = shared.popups.try_borrow().ok()?;
    let p = popups.as_ref()?;
    let (x, y) = area.translate_coordinates(&p.overlay, 0, 0)?;
    let size = vec2(p.overlay.allocated_width().max(1) as f32, p.overlay.allocated_height().max(1) as f32);
    Some(Rect::from_min_size(vec2(-x as f32, -y as f32), size))
}

/// A popup's own widget, painting `image` and handing its pointer input to the area's UI.
fn popup_widget(area: &gtk::DrawingArea, shared: &Rc<Shared>, id: Id, image: &Rc<RefCell<Option<cairo::ImageSurface>>>, input: &Rc<Cell<bool>>) -> gtk::DrawingArea {
    let widget = gtk::DrawingArea::new();
    widget.set_can_focus(false);
    widget.add_events(
        gdk::EventMask::POINTER_MOTION_MASK
            | gdk::EventMask::BUTTON_PRESS_MASK
            | gdk::EventMask::BUTTON_RELEASE_MASK
            | gdk::EventMask::SCROLL_MASK
            | gdk::EventMask::SMOOTH_SCROLL_MASK
            | gdk::EventMask::ENTER_NOTIFY_MASK
            | gdk::EventMask::LEAVE_NOTIFY_MASK,
    );
    widget.connect_draw({
        let image = image.clone();
        move |_, cr| {
            if let Some(image) = image.borrow().as_ref() {
                let _ = cr.set_source_surface(image, 0.0, 0.0);
                let _ = cr.paint();
            }
            glib::Propagation::Stop
        }
    });
    let weak = || (Rc::downgrade(shared), area.downgrade());
    widget.connect_realize({
        let (shared, area, input) = (weak().0, weak().1, input.clone());
        move |widget| {
            set_takes_input(widget, input.get());
            if let (Some(shared), Some(area), Some(window)) = (shared.upgrade(), area.upgrade(), widget.window())
                && let Some(c) = shared.cursor.get()
            {
                window.set_cursor(gdk::Cursor::from_name(&area.display(), convert::cursor_name(c)).as_ref());
            }
        }
    });
    // (Each event as the area's own, at its place on the popup)
    let forward = move |kind: Held| {
        let (shared, area) = weak();
        move |_: &gtk::DrawingArea, e: &gdk::Event| {
            if let (Some(shared), Some(area)) = (shared.upgrade(), area.upgrade()) {
                let came = came(&shared);
                input_event(&area, &shared, Pending::Popup(id, e.clone(), came), kind);
            }
        }
    };
    let motion = forward(Held::Other);
    widget.connect_motion_notify_event(move |w, e| {
        motion(w, e);
        glib::Propagation::Stop
    });
    let enter = forward(Held::Other);
    widget.connect_enter_notify_event(move |w, e| {
        enter(w, e);
        glib::Propagation::Stop
    });
    let leave = forward(Held::Other);
    widget.connect_leave_notify_event(move |w, e| {
        leave(w, e);
        glib::Propagation::Stop
    });
    let press = forward(Held::Press);
    widget.connect_button_press_event({
        let area = area.downgrade();
        move |w, e| {
            // (GTK's own double and triple click events: Fabric UI counts clicks itself)
            if e.event_type() != gdk::EventType::ButtonPress {
                return glib::Propagation::Stop;
            }
            // Keys typed after go to the popup's widgets, through the area
            if let Some(area) = area.upgrade()
                && !area.has_focus()
            {
                area.grab_focus();
            }
            press(w, e);
            glib::Propagation::Stop
        }
    });
    let release = forward(Held::Other);
    widget.connect_button_release_event(move |w, e| {
        release(w, e);
        glib::Propagation::Stop
    });
    let scroll = forward(Held::Other);
    widget.connect_scroll_event(move |w, e| {
        scroll(w, e);
        glib::Propagation::Stop
    });
    widget
}

/// A popup's widget takes the pointer (`true`), or lets it through to what's under it, as a
/// closed popup fading out does.
fn set_takes_input(widget: &gtk::DrawingArea, input: bool) {
    let Some(window) = widget.window() else { return };
    if input {
        let ptr: *mut gdk::ffi::GdkWindow = window.to_glib_none().0;
        // SAFETY: the widget's own window; no shape is the whole window again
        unsafe { gdk::ffi::gdk_window_input_shape_combine_region(ptr, std::ptr::null_mut(), 0, 0) };
    } else {
        window.input_shape_combine_region(&cairo::Region::create(), 0, 0);
    }
}

/// Shows the popups a frame drew in widgets of their own, bottom to top, where the frame placed
/// them: those shown already get the new picture (and place), new ones a widget, and those
/// closed lose theirs.
fn sync_popups(area: &gtk::DrawingArea, shared: &Rc<Shared>, drawn: Vec<Drawn>) {
    let mut popups = shared.popups.borrow_mut();
    let Some(Popups { overlay, layer, shown, .. }) = popups.as_mut() else { return };
    let Some((ox, oy)) = area.translate_coordinates(overlay, 0, 0) else { return };
    let before: Vec<Id> = shown.iter().map(|s| s.id).collect();
    shown.retain(|s| {
        let open = drawn.iter().any(|d| d.id == s.id);
        if !open {
            layer.remove(&s.widget);
        }
        open
    });
    let mut order = Vec::with_capacity(drawn.len());
    // Popups drawn elsewhere than the frame before drew them, and how far
    let mut moved = Vec::new();
    for d in drawn {
        let min = vec2(ox as f32, oy as f32) + d.rect.min;
        let at = gdk::Rectangle::new(
            (ox as f32 + d.rect.min.x).round() as i32,
            (oy as f32 + d.rect.min.y).round() as i32,
            d.rect.width().ceil().max(1.0) as i32,
            d.rect.height().ceil().max(1.0) as i32,
        );
        let i = match shown.iter().position(|s| s.id == d.id) {
            Some(i) => {
                let s = &mut shown[i];
                if (s.at.x(), s.at.y()) != (at.x(), at.y()) {
                    layer.move_(&s.widget, at.x(), at.y());
                }
                if (s.at.width(), s.at.height()) != (at.width(), at.height()) {
                    s.widget.set_size_request(at.width(), at.height());
                }
                if min != s.drawn {
                    moved.push((s.id, min - s.drawn));
                }
                s.at = at;
                s.drawn = min;
                i
            }
            None => {
                let image = Rc::new(RefCell::new(None));
                let input = Rc::new(Cell::new(d.open));
                let widget = popup_widget(area, shared, d.id, &image, &input);
                widget.set_size_request(at.width(), at.height());
                layer.put(&widget, at.x(), at.y());
                widget.show();
                shown.push(Shown { id: d.id, widget, image, at, drawn: min, input });
                shown.len() - 1
            }
        };
        if shown[i].input.replace(d.open) != d.open {
            set_takes_input(&shown[i].widget, d.open);
        }
        shown[i].image.replace(d.image);
        shown[i].widget.queue_draw();
        order.push(d.id);
    }
    // Bottom to top as drawn (a new one is on top already)
    shown.sort_by_key(|s| order.iter().position(|id| *id == s.id));
    let kept: Vec<Id> = before.into_iter().filter(|id| order.contains(id)).collect();
    if !order.starts_with(&kept) {
        for s in shown.iter() {
            if let Some(window) = s.widget.window() {
                window.raise();
            }
        }
    }
    // Over the overlay's other children (a drawer floated over the page after the layer was
    // added), but for other areas' popups
    if !shown.is_empty() {
        let children = overlay.children();
        let above = children.iter().skip_while(|c| *c != layer.upcast_ref::<gtk::Widget>()).skip(1);
        if above.clone().any(|c| c.widget_name() != POPUP_LAYER) {
            overlay.reorder_overlay(layer, -1);
        }
    }
    drop(popups);
    // The pointer resting on a popup drawn elsewhere is elsewhere on it (see `GtkInput::popup_moved`):
    // what the UI has now changes at once, since the events still to be handled are taken from
    // where it's drawn now (`handle_popup`)
    for (id, by) in moved {
        let (dx, dy) = (f64::from(by.x), f64::from(by.y));
        match shared.state.try_borrow_mut() {
            Ok(mut s) => s.input.popup_moved(id, dx, dy),
            Err(_) => when_free(area, shared, move |_, shared| shared.state.borrow_mut().input.popup_moved(id, dx, dy)),
        }
    }
}

/// A hidden area's popups are taken away (shown again with its next frame), and a destroyed
/// one's layer.
fn connect_popups(area: &gtk::DrawingArea, shared: &Rc<Shared>) {
    area.connect_unmap({
        let shared = Rc::downgrade(shared);
        move |_| {
            if let Some(shared) = shared.upgrade() {
                close_popups(&shared, false);
            }
        }
    });
    area.connect_destroy({
        let shared = Rc::downgrade(shared);
        move |_| {
            if let Some(shared) = shared.upgrade() {
                close_popups(&shared, true);
            }
        }
    });
}

fn connect_draw(area: &gtk::DrawingArea, shared: &Rc<Shared>) {
    area.connect_draw({
        let shared = shared.clone();
        move |area, cr| {
            // (Signals that came before it go into this frame)
            drain(area, &shared);
            if ensure_presenter(area, &shared) {
                surface_draw(area, &shared, cr);
                return glib::Propagation::Stop;
            }
            // Asked to draw while a frame runs (the app drawing the area, or running a dialog
            // from its closure): drawn again once that frame is done
            let Ok(s) = shared.state.try_borrow_mut() else {
                shared.missed_draw.set(true);
                return glib::Propagation::Stop;
            };
            // Drawn by GTK's paint for something over it (a popup's widget drawn again, a drawer
            // floated over it), with no frame asked for and its size the same: the last frame
            // painted again. A frame then would ask the popup's widget to draw again, and so on,
            // every refresh. (Drawn by a call of `gtk_widget_draw` outside GTK's paint, a frame
            // runs, as it always has)
            let (pixels, _) = area_pixels(area);
            let painting = gtk::current_event().is_some_and(|e| e.event_type() == gdk::EventType::Expose);
            if painting
                && !shared.wanted.get()
                && let Some(image) = s.surface.as_ref().filter(|i| [i.width() as u32, i.height() as u32] == pixels)
            {
                let _ = cr.set_source_surface(image, 0.0, 0.0);
                let _ = cr.paint();
                return glib::Propagation::Stop;
            }
            run_frame(area, &shared, s, Some(cr), By::Gtk);
            glib::Propagation::Stop
        }
    });
    area.connect_scale_factor_notify(|area| area.queue_draw());
}

/// GTK draws the area while it presents on a surface: its place in the window is left clear, so
/// the surface under the window shows there, and a frame is drawn now when one is wanted (the
/// widget asked to draw) or the area is placed or sized otherwise than the surface shows (then
/// presented with the window's commit, so the two change together).
fn surface_draw(area: &gtk::DrawingArea, shared: &Rc<Shared>, cr: &cairo::Context) {
    // (Under what's drawn after it: popups, web views, drawers over the area.) A see-through
    // area's place is left clear only where its frame draws: what GTK drew under the rest shows
    cr.save().ok();
    cr.set_operator(cairo::Operator::Clear);
    let reshaped = shared.see_through.get() && shared.drawn.get() != shared.cleared.get();
    if shared.see_through.get() {
        if let Some(r) = shared.drawn.get() {
            cr.rectangle(f64::from(r.min.x.floor()), f64::from(r.min.y.floor()), f64::from(r.max.x.ceil() - r.min.x.floor()), f64::from(r.max.y.ceil() - r.min.y.floor()));
            cr.clip();
            let _ = cr.paint();
        }
        shared.cleared.set(shared.drawn.get());
    } else {
        let _ = cr.paint();
    }
    cr.restore().ok();
    let Some(toplevel) = area.toplevel() else { return };
    // The window isn't opaque where it's clear (GtkWindow says it is when sized and styled)
    if let Some(window) = toplevel.window() {
        window.set_opaque_region(None);
    }
    let stale = {
        let Ok(mut p) = shared.presenter.try_borrow_mut() else { return };
        let Some(p) = p.as_mut() else { return };
        if let Some((x, y)) = area.translate_coordinates(&toplevel, 0, 0) {
            p.subsurface().set_position(x, y);
        }
        let (pixels, scale) = area_pixels(area);
        let stale = p.stale(pixels, scale) || reshaped;
        if stale {
            p.subsurface().set_sync(true);
            shared.desync_after_paint.set(true);
        }
        stale
    };
    restack(&toplevel);
    if !(stale || shared.wanted.get()) {
        return;
    }
    let Ok(s) = shared.state.try_borrow_mut() else {
        shared.missed_draw.set(true);
        return;
    };
    run_frame(area, shared, s, None, By::Gtk);
}

/// The area's size in pixels, and its scale.
fn area_pixels(area: &gtk::DrawingArea) -> ([u32; 2], i32) {
    let scale = area.scale_factor().max(1);
    let (w, h) = (area.allocated_width().max(1), area.allocated_height().max(1));
    ([(w * scale) as u32, (h * scale) as u32], scale)
}

/// How the widget is sized and shown, to tell whether a frame's output handler changed it.
fn sizing(area: &gtk::DrawingArea) -> ((i32, i32), bool) {
    (area.size_request(), area.is_visible())
}

/// Runs a frame with the state `s` and does what it asked: painted with `cr` (cairo), or
/// presented on the area's surface (None) once its output is handled, as `by` says.
fn run_frame(area: &gtk::DrawingArea, shared: &Rc<Shared>, mut s: RefMut<'_, State>, cr: Option<&cairo::Context>, by: By) {
    shared.wanted.set(false);
    shared.in_frame.set(cr.is_none());
    let window = popup_window(area, shared);
    let sized = sizing(area);
    let asks = match cr {
        Some(cr) => s.frame(area, Paint::Cairo(cr), window),
        None => s.frame(area, Paint::Surface, window),
    };
    shared.tab_stops.set(s.ctx.has_tab_stops());
    shared.had_input.set(s.had_input);
    shared.last_ms.set(s.last_ms);
    shared.last_error.replace(s.last_error.clone());
    drop(s);
    let (pixels, scale, clear) = (asks.pixels, asks.scale, asks.clear);
    shared.drawn.set(asks.drawn);
    let out = apply(area, shared, asks);
    let missed = if cr.is_some() {
        None
    } else if by == By::Paced && (sizing(area) != sized || (shared.see_through.get() && shared.drawn.get() != shared.cleared.get())) {
        // The output's handler sized the area otherwise (a drawer's edge dragged), or a
        // see-through area drew elsewhere than GTK left clear for it (a drawer sliding): this
        // frame isn't shown; GTK's draw presents the next with the window's commit, so the place
        // left clear and the frame move together
        shared.wanted.set(true);
        area.queue_draw();
        None
    } else {
        #[cfg(test)]
        shared.presented.borrow_mut().push((by, pixels[0]));
        present(shared, &out, pixels, scale, clear)
    };
    // A frame asked for while this one ran waits for its frame callback (or goes now, none asked)
    if shared.in_frame.replace(false) && shared.wanted.get() && shared.callback.borrow().is_none() && missed.is_none() {
        draw_soon(area, shared);
    }
    match missed {
        Some(Missed::Failed(why)) => {
            eprintln!("fabric_gtk: frames can't be presented with the GPU ({why}); painting them with cairo");
            teardown(shared);
            shared.mode.set(Mode::Cairo);
            area.queue_draw();
        }
        // (Tried again in a while, not at once: the window may be hidden)
        Some(Missed::Skipped) => {
            shared.wanted.set(true);
            let (weak, widget) = (Rc::downgrade(shared), area.downgrade());
            glib::timeout_add_local_once(std::time::Duration::from_millis(50), move || {
                if let (Some(shared), Some(area)) = (weak.upgrade(), widget.upgrade()) {
                    request_frame(&area, &shared);
                }
            });
        }
        None => {}
    }
    drain(area, shared);
    if shared.missed_draw.take() {
        request_frame(area, shared);
    }
}

/// Asks for a frame: on a surface, drawn when the compositor is ready for one (the last one's
/// frame callback came), so however often asked, at most one a refresh; with cairo, on GTK's next
/// draw of the area.
fn request_frame(area: &gtk::DrawingArea, shared: &Rc<Shared>) {
    if shared.mode.get() != Mode::Surface {
        area.queue_draw();
        return;
    }
    shared.wanted.set(true);
    let waiting = shared.in_frame.get() || shared.callback.try_borrow().map_or(true, |c| c.is_some());
    if !waiting {
        draw_soon(area, shared);
    }
}

/// Draws the frame wanted once the input waiting has been handled (at GTK's redraw priority).
fn draw_soon(area: &gtk::DrawingArea, shared: &Rc<Shared>) {
    if shared.idle_asked.replace(true) {
        return;
    }
    let (weak, widget) = (Rc::downgrade(shared), area.downgrade());
    glib::idle_add_local_full(glib::Priority::from(gdk::ffi::GDK_PRIORITY_REDRAW), move || {
        if let (Some(shared), Some(area)) = (weak.upgrade(), widget.upgrade()) {
            shared.idle_asked.set(false);
            paced_frame(&area, &shared);
        }
        glib::ControlFlow::Break
    });
}

/// Draws the frame wanted on the area's surface, unless GTK is to draw the area anyway (placed or
/// sized otherwise than its surface shows: the frame goes with that draw).
fn paced_frame(area: &gtk::DrawingArea, shared: &Rc<Shared>) {
    drain(area, shared);
    if !shared.wanted.get() || shared.mode.get() != Mode::Surface {
        return;
    }
    let stale = match shared.presenter.try_borrow() {
        Ok(p) => p.as_ref().is_none_or(|p| {
            let (pixels, scale) = area_pixels(area);
            p.stale(pixels, scale)
        }),
        Err(_) => return,
    };
    if stale || !area.is_mapped() {
        area.queue_draw();
        return;
    }
    let Ok(s) = shared.state.try_borrow_mut() else {
        shared.missed_draw.set(true);
        return;
    };
    run_frame(area, shared, s, None, By::Paced);
}

/// Just before a frame is committed to the surface: asks for its frame callback, which says when
/// the compositor is ready for the next.
fn before_commit(shared: &Rc<Shared>, sub: &Subsurface) {
    if let Some(old) = shared.callback.borrow_mut().take() {
        old.cancel();
    }
    let data = Box::into_raw(Box::new(Rc::downgrade(shared)));
    let Some(proxy) = sub.frame(&FRAME_DONE, data.cast()) else {
        // SAFETY: just made, and given to nothing
        drop(unsafe { Box::from_raw(data) });
        return;
    };
    shared.callback.replace(Some(Callback { wl: sub.wayland().clone(), proxy, data }));
    if let Some(old) = shared.callback_timer.take() {
        old.remove();
    }
    // Fifo waits for the compositor itself; with Mailbox no answer comes while the window is
    // hidden, and frames go on slowly then (the app's own work follows them)
    let waits = shared.presenter.try_borrow().map_or(true, |p| p.as_ref().is_none_or(|p| p.waits()));
    if !waits {
        let weak = Rc::downgrade(shared);
        let id = glib::timeout_add_local_once(std::time::Duration::from_secs(1), move || {
            let Some(shared) = weak.upgrade() else { return };
            shared.callback_timer.take();
            if let Some(c) = shared.callback.borrow_mut().take() {
                c.cancel();
            }
            frame_ready(&shared);
        });
        shared.callback_timer.replace(Some(id));
    }
}

static FRAME_DONE: CallbackListener = CallbackListener { done: frame_done };

/// The compositor is ready for the area's next frame.
unsafe extern "C" fn frame_done(data: *mut std::ffi::c_void, proxy: *mut wayland::Proxy, _time: u32) {
    // SAFETY: the data given with the listener, by `before_commit`: this is its only use
    let weak = unsafe { Box::from_raw(data as *mut Weak<Shared>) };
    let Some(shared) = weak.upgrade() else {
        // (The area is gone, and its presenter: the display stays)
        if let Some(wl) = gdk::Display::default().and_then(|d| Wayland::of(&d)) {
            Subsurface::destroy_callback(&wl, proxy);
        }
        return;
    };
    let mine = shared.callback.try_borrow_mut().ok().and_then(|mut c| c.take_if(|c| c.proxy == proxy));
    match mine {
        Some(c) => Subsurface::destroy_callback(&c.wl, c.proxy),
        None => return,
    }
    if let Some(t) = shared.callback_timer.take() {
        t.remove();
    }
    frame_ready(&shared);
}

/// The compositor is ready for a frame: the one wanted is drawn.
fn frame_ready(shared: &Rc<Shared>) {
    if shared.wanted.get()
        && let Some(area) = shared.widget.upgrade()
    {
        draw_soon(&area, shared);
    }
}

thread_local! {
    /// The areas presenting on surfaces now, to stack their surfaces as GTK draws the areas.
    static PRESENTING: RefCell<Vec<Weak<Shared>>> = const { RefCell::new(Vec::new()) };
    /// Each window surface's subsurfaces, bottom to top, as last stacked.
    static STACKED: RefCell<HashMap<usize, Vec<usize>>> = RefCell::new(HashMap::new());
    /// The area each GDK window is, for its invalidate handler.
    static INVALIDATED: RefCell<HashMap<usize, Weak<Shared>>> = RefCell::new(HashMap::new());
}

/// Makes the area's surface when it can present on one and hasn't (or its window's surface is a
/// new one), and says whether it presents on one.
fn ensure_presenter(area: &gtk::DrawingArea, shared: &Rc<Shared>) -> bool {
    if shared.mode.get() == Mode::Cairo {
        return false;
    }
    let Some(gpu) = shared.gpu.as_ref() else {
        shared.mode.set(Mode::Cairo);
        return false;
    };
    let Some(wl) = Wayland::of(&area.display()) else {
        shared.mode.set(Mode::Cairo);
        return false;
    };
    // (An offscreen window, or one not shown yet, has none: cairo until it has)
    let Some(top) = area.toplevel().and_then(|t| t.window()) else { return false };
    let Some(parent) = wl.surface_of(&top) else { return false };
    let Ok(current) = shared.presenter.try_borrow().map(|p| p.as_ref().map(|p| p.parent())) else { return true };
    match current {
        Some(p) if p == parent => return true,
        Some(_) => teardown(shared),
        None => {}
    }
    match Presenter::new(&wl, parent, gpu) {
        Ok(p) => {
            shared.presenter.replace(Some(p));
            shared.mode.set(Mode::Surface);
            if let Some(clock) = top.frame_clock() {
                let weak = Rc::downgrade(shared);
                let id = clock.connect_after_paint(move |clock| {
                    if let Some(shared) = weak.upgrade() {
                        after_paint(&shared, clock);
                    }
                });
                shared.clock.replace(Some((clock, id)));
            }
            PRESENTING.with(|p| p.borrow_mut().push(Rc::downgrade(shared)));
            true
        }
        Err(why) => {
            eprintln!("fabric_gtk: frames can't be presented with the GPU ({why}); painting them with cairo");
            shared.mode.set(Mode::Cairo);
            false
        }
    }
}

/// After the window's surface was committed (GDK commits it in its own after-paint, connected
/// first): a frame presented with it in sync mode is, so the subsurface shows its frames at once
/// again; and a hidden area's surface goes once the window has painted over its place.
fn after_paint(shared: &Rc<Shared>, clock: &gdk::FrameClock) {
    if shared.desync_after_paint.take() {
        match shared.presenter.try_borrow_mut() {
            Ok(mut p) => {
                if let Some(p) = p.as_mut() {
                    p.subsurface().set_sync(false);
                }
            }
            Err(_) => shared.desync_after_paint.set(true),
        }
    }
    if let Some(at) = shared.teardown_after.get()
        && clock.frame_counter() > at
    {
        shared.teardown_after.set(None);
        if !shared.widget.upgrade().is_some_and(|w| w.is_mapped()) {
            teardown(shared);
        }
    }
}

/// The area's surface goes (frames are drawn as GTK draws it until it has one again).
fn teardown(shared: &Rc<Shared>) {
    if let Some(c) = shared.callback.borrow_mut().take() {
        c.cancel();
    }
    if let Some(t) = shared.callback_timer.take() {
        t.remove();
    }
    if let Some((clock, id)) = shared.clock.take() {
        clock.disconnect(id);
    }
    let gone = shared.presenter.borrow_mut().take();
    if let Some(p) = &gone {
        STACKED.with(|s| s.borrow_mut().remove(&(p.parent() as usize)));
    }
    drop(gone);
    shared.desync_after_paint.set(false);
    shared.teardown_after.set(None);
    if shared.mode.get() == Mode::Surface {
        shared.mode.set(Mode::Untried);
    }
    PRESENTING.with(|p| p.borrow_mut().retain(|w| w.upgrade().is_some_and(|s| !Rc::ptr_eq(&s, shared))));
}

/// Stacks the subsurfaces of `toplevel`'s areas in the order GTK draws the areas (a drawer
/// floated over the page above the page's), when that changed.
fn restack(toplevel: &gtk::Widget) {
    let areas: Vec<Rc<Shared>> = PRESENTING.with(|p| p.borrow().iter().filter_map(Weak::upgrade).collect());
    if areas.is_empty() {
        return;
    }
    let mut order: Vec<Rc<Shared>> = Vec::new();
    walk(toplevel, &mut |w| {
        if let Some(a) = areas.iter().find(|a| a.widget.upgrade().is_some_and(|aw| aw.upcast_ref::<gtk::Widget>() == w)) {
            order.push(a.clone());
        }
    });
    let mut by_parent: HashMap<usize, Vec<(usize, Rc<Shared>)>> = HashMap::new();
    for a in order {
        let Ok(ids) = a.presenter.try_borrow().map(|p| p.as_ref().map(|p| (p.parent() as usize, p.surface() as usize))) else { return };
        let Some((parent, surface)) = ids else { continue };
        by_parent.entry(parent).or_default().push((surface, a));
    }
    for (parent, list) in by_parent {
        let surfaces: Vec<usize> = list.iter().map(|(s, _)| *s).collect();
        let same = STACKED.with(|s| s.borrow().get(&parent) == Some(&surfaces));
        if same {
            continue;
        }
        // Each placed directly below the window's surface, so above those placed before
        for (_, a) in &list {
            if let Ok(mut p) = a.presenter.try_borrow_mut()
                && let Some(p) = p.as_mut()
            {
                p.subsurface().place_below_parent();
            }
        }
        STACKED.with(|s| s.borrow_mut().insert(parent, surfaces));
    }
}

/// Calls `f` with `w` and each widget in it, in the order GTK draws them.
fn walk(w: &gtk::Widget, f: &mut impl FnMut(&gtk::Widget)) {
    f(w);
    if let Some(c) = w.downcast_ref::<gtk::Container>() {
        for child in c.children() {
            walk(&child, f);
        }
    }
}

/// What presenting needs from the widget's life: hidden, its surface goes once the window has
/// painted over its place (or at once, the window hidden too); destroyed, at once. And asking GTK
/// to draw the widget asks for a frame, as with cairo (`invalidated`).
fn connect_presenting(area: &gtk::DrawingArea, shared: &Rc<Shared>) {
    area.connect_unmap({
        let shared = Rc::downgrade(shared);
        move |area| {
            let Some(shared) = shared.upgrade() else { return };
            if shared.presenter.try_borrow().map_or(true, |p| p.is_none()) {
                return;
            }
            let shown = area.toplevel().is_some_and(|t| t.is_mapped());
            match shared.clock.borrow().as_ref() {
                Some((clock, _)) if shown => shared.teardown_after.set(Some(clock.frame_counter())),
                _ => shared.teardown_after.set(Some(-1)),
            }
            if !shown {
                teardown(&shared);
            }
        }
    });
    area.connect_map({
        let shared = Rc::downgrade(shared);
        move |_| {
            if let Some(shared) = shared.upgrade() {
                shared.teardown_after.set(None);
            }
        }
    });
    area.connect_destroy({
        let shared = Rc::downgrade(shared);
        move |_| {
            if let Some(shared) = shared.upgrade() {
                teardown(&shared);
            }
        }
    });
    area.connect_realize({
        let shared = Rc::downgrade(shared);
        move |area| {
            let Some(window) = area.window() else { return };
            let ptr: *mut gdk::ffi::GdkWindow = window.to_glib_none().0;
            INVALIDATED.with(|m| m.borrow_mut().insert(ptr as usize, shared.clone()));
            // SAFETY: the area's own window, and a handler that only reads the map above
            unsafe { gdk::ffi::gdk_window_set_invalidate_handler(ptr, Some(invalidated)) };
        }
    });
    area.connect_unrealize(|area| {
        let Some(window) = area.window() else { return };
        let ptr: *mut gdk::ffi::GdkWindow = window.to_glib_none().0;
        INVALIDATED.with(|m| m.borrow_mut().remove(&(ptr as usize)));
        // SAFETY: the area's own window
        unsafe { gdk::ffi::gdk_window_set_invalidate_handler(ptr, None) };
    });
}

/// GDK invalidated the area's window: GTK was asked to draw the widget (or it was sized or
/// placed), which asks for a frame.
unsafe extern "C" fn invalidated(window: *mut gdk::ffi::GdkWindow, _: *mut cairo::ffi::cairo_region_t) {
    INVALIDATED.with(|m| {
        if let Ok(m) = m.try_borrow()
            && let Some(shared) = m.get(&(window as usize)).and_then(Weak::upgrade)
        {
            shared.wanted.set(true);
        }
    });
}

/// Asks for a frame on the widget's next frame clock tick (one a tick however often asked), or
/// when its surface is next ready for one.
fn repaint_soon(area: &gtk::DrawingArea, shared: &Rc<Shared>) {
    if shared.mode.get() == Mode::Surface {
        request_frame(area, shared);
        return;
    }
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
    // (Sooner than a refresh is the next frame)
    if delay.is_zero() && shared.mode.get() == Mode::Surface {
        request_frame(area, shared);
        return;
    }
    let (weak, area) = (Rc::downgrade(shared), area.downgrade());
    let id = glib::timeout_add_local_once(delay, move || {
        if let (Some(shared), Some(area)) = (weak.upgrade(), area.upgrade()) {
            // (Gone once it has run: not to be removed)
            shared.repaint_timer.take();
            request_frame(&area, &shared);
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
    request_frame(area, shared);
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
    request_frame(area, shared);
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
    request_frame(area, shared);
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
        Pending::Dropped(files, x, y) => shared.state.borrow_mut().input.files_dropped(files, x, y),
        Pending::Moved(dx, dy) => shared.state.borrow_mut().input.widget_moved(dx, dy),
        Pending::Popup(id, e, came) => handle_popup(area, shared, id, &e, came),
        Pending::PressedElsewhere(x, y, came) => {
            let mut s = shared.state.borrow_mut();
            // (Where nothing of the area's is, only what closes on a press outside sees it)
            s.input.pointer_moved(x, y);
            s.input.button_timed(1, true, came);
            s.input.button_timed(1, false, came);
            s.input.pointer_left();
        }
    }
}

/// Turns a GDK pointer event on popup `id`'s own widget, which came at `came`, into the UI's
/// input at that place on the popup.
fn handle_popup(area: &gtk::DrawingArea, shared: &Rc<Shared>, id: Id, e: &gdk::Event, came: f64) {
    // GDK's place is from where GTK has the popup's widget now, which is where the last frame drew
    // it only once GTK has placed it again: taken from where it's drawn, as the UI takes it
    let (ex, ey) = drawn_offset(shared, id);
    let on_drawn = |(x, y): (f64, f64)| (x + ex, y + ey);
    if let Some(e) = e.downcast_ref::<gdk::EventMotion>() {
        let (x, y) = on_drawn(e.position());
        let mut s = shared.state.borrow_mut();
        s.input.pointer_moved_on_popup(id, x, y);
        s.input.set_modifiers(e.state().bits());
        s.input.buttons_in_state(e.state().bits());
    } else if let Some(e) = e.downcast_ref::<gdk::EventCrossing>() {
        let mut s = shared.state.borrow_mut();
        if e.event_type() == gdk::EventType::EnterNotify {
            let (x, y) = on_drawn(e.position());
            s.input.pointer_moved_on_popup(id, x, y);
        } else {
            s.input.pointer_left_popup(id);
        }
    } else if let Some(e) = e.downcast_ref::<gdk::EventButton>() {
        let (x, y) = on_drawn(e.position());
        let down = e.event_type() == gdk::EventType::ButtonPress;
        // A press held behind a Tab that took focus away brings it back, as in the area
        if down && !area.has_focus() {
            area.grab_focus();
        }
        let mut s = shared.state.borrow_mut();
        s.input.pointer_moved_on_popup(id, x, y);
        if down {
            s.input.set_modifiers(e.state().bits());
        }
        s.input.button_timed(e.button(), down, came);
    } else if let Some(e) = e.downcast_ref::<gdk::EventScroll>() {
        let mut s = shared.state.borrow_mut();
        s.input.set_modifiers(e.state().bits());
        s.input.scroll(scroll_of(e));
    }
}

/// How far popup `id`'s widget is now from where the last frame drew the popup, in the overlay's
/// points: GTK places a widget moved (`sync_popups`) only when it next lays the window out, and
/// draws whole points.
fn drawn_offset(shared: &Shared, id: Id) -> (f64, f64) {
    let Ok(popups) = shared.popups.try_borrow() else { return (0.0, 0.0) };
    let Some(p) = popups.as_ref() else { return (0.0, 0.0) };
    let Some(s) = p.shown.iter().find(|s| s.id == id) else { return (0.0, 0.0) };
    let Some((x, y)) = s.widget.translate_coordinates(&p.overlay, 0, 0) else { return (0.0, 0.0) };
    (f64::from(x) - f64::from(s.drawn.x), f64::from(y) - f64::from(s.drawn.y))
}

/// Which way GDK's scroll event turns the wheel.
fn scroll_of(e: &gdk::EventScroll) -> Scroll {
    match e.direction() {
        gdk::ScrollDirection::Up => Scroll::Up,
        gdk::ScrollDirection::Down => Scroll::Down,
        gdk::ScrollDirection::Left => Scroll::Left,
        gdk::ScrollDirection::Right => Scroll::Right,
        _ => {
            let (dx, dy) = e.delta();
            Scroll::Smooth { dx, dy }
        }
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
        let mut s = shared.state.borrow_mut();
        s.input.set_modifiers(e.state().bits());
        s.input.scroll(scroll_of(e));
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

/// Files dragged in from another app (a file manager's `text/uri-list`) are taken where they're
/// let go, as `InputEvent::Dropped`; addresses that aren't local files are left out.
fn connect_drops(area: &gtk::DrawingArea, shared: &Rc<Shared>) {
    let targets = [gtk::TargetEntry::new("text/uri-list", gtk::TargetFlags::OTHER_APP, 0)];
    area.drag_dest_set(gtk::DestDefaults::ALL, &targets, gdk::DragAction::COPY);
    area.connect_drag_data_received({
        let shared = shared.clone();
        move |area, _, x, y, data, _, _| {
            let files: Vec<std::path::PathBuf> = data.uris().iter().filter_map(|uri| glib::filename_from_uri(uri).ok().map(|(path, _)| path)).collect();
            if !files.is_empty() {
                input_event(area, &shared, Pending::Dropped(files, f64::from(x), f64::from(y)), Held::Other);
            }
        }
    });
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
fn apply(area: &gtk::DrawingArea, shared: &Rc<Shared>, asks: Asks) -> FrameOutput {
    // The popups' widgets first, so a new one gets the cursor asked for now
    sync_popups(area, shared, asks.popups);
    if let Some(c) = asks.cursor {
        shared.cursor.set(Some(c));
        let cursor = gdk::Cursor::from_name(&area.display(), convert::cursor_name(c));
        let popups = shared.popups.borrow();
        let shown = popups.as_ref().map(|p| p.shown.as_slice()).unwrap_or_default();
        for window in area.window().into_iter().chain(shown.iter().filter_map(|s| s.widget.window())) {
            window.set_cursor(cursor.as_ref());
        }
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
                        request_frame(area, shared);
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
                        request_frame(area, shared);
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
    asks.output
}

/// Presents frame `out` on the area's surface, or says why it wasn't.
fn present(shared: &Rc<Shared>, out: &FrameOutput, pixels: [u32; 2], scale: i32, clear: Color) -> Option<Missed> {
    let began = Instant::now();
    let (Ok(mut s), Ok(mut presenter)) = (shared.state.try_borrow_mut(), shared.presenter.try_borrow_mut()) else {
        // (Held by a frame running now, from the handler: that one is presented)
        return None;
    };
    let presenter = presenter.as_mut()?;
    let s = &mut *s;
    let frame = crate::present::Frame { out, pixels, scale, clear };
    let missed = presenter.present(&mut s.renderer, &mut s.ctx.fonts, &frame, |sub| before_commit(shared, sub)).err();
    if missed.is_none() {
        s.last_error = None;
        shared.last_error.replace(None);
    }
    shared.last_ms.set(shared.last_ms.get() + began.elapsed().as_secs_f64() * 1000.0);
    missed
}

impl State {
    /// Runs a frame at the widget's size and scale, and paints or presents it (`paint`).
    /// `window` is where popups shown outside the area may go (`FabricArea::show_popups_over`),
    /// in its points.
    fn frame(&mut self, area: &gtk::DrawingArea, paint: Paint<'_>, window: Option<Rect>) -> Asks {
        let began = Instant::now();
        let scale = area.scale_factor().max(1);
        let size = vec2(area.allocated_width().max(1) as f32, area.allocated_height().max(1) as f32);
        let pixels = [(size.x as i32 * scale) as u32, (size.y as i32 * scale) as u32];
        self.ctx.set_pixels_per_point(scale as f32);
        let input = self.input.take(self.start.elapsed().as_secs_f64());
        self.had_input = had_input(&input);
        if self.ctx.separate_popups() {
            self.ctx.set_window_rect(window);
        }
        let app = &mut self.app;
        let mut out = self.ctx.run(input, Rect::from_min_size(Vec2::ZERO, size), |ui| app(ui));
        let clear = self.clear.unwrap_or(self.ctx.theme.panel_bg);
        match paint {
            Paint::Cairo(cr) => {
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
            }
            // (The image cairo painted isn't needed while frames are presented)
            Paint::Surface => self.surface = None,
        }
        let drawn = drawn_bounds(&out);
        let mut popups = Vec::with_capacity(out.popups.len());
        for p in &mut out.popups {
            let image = self.draw_popup(p, scale);
            let open = self.ctx.popup_rects().iter().any(|(id, _)| *id == p.id);
            popups.push(Drawn { id: p.id, rect: p.rect, image, open });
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
            popups,
            output: out,
            drawn,
            pixels,
            scale,
            clear,
        }
    }

    /// Draws popup `p` on its own, over nothing, into an image for its widget: its size in
    /// points at `scale`. None when it couldn't be drawn (`last_error` says why).
    fn draw_popup(&mut self, p: &mut PopupOutput, scale: i32) -> Option<cairo::ImageSurface> {
        let size = p.rect.size();
        let pixels = [(size.x * scale as f32).ceil().max(1.0) as u32, (size.y * scale as f32).ceil().max(1.0) as u32];
        let main = &self.renderer;
        let renderer = self.popup_renderer.get_or_insert_with(|| OffscreenRenderer::new(main.device(), main.queue(), pixels, ImageFormat::Bgra8));
        renderer.set_size(pixels);
        // (Its quads, lent and given back, for the output's handler)
        let frame = FrameOutput { quads: std::mem::take(&mut p.quads), cmds: std::mem::take(&mut p.cmds), images: p.images.clone(), ..Default::default() };
        let image = match renderer.render(&mut self.ctx.fonts, &frame, scale as f32, Color::TRANSPARENT) {
            Ok(image) => fill_surface(None, image, pixels, scale),
            Err(e) => {
                if self.last_error.is_none() {
                    eprintln!("fabric_gtk: a popup couldn't be drawn: {e}");
                }
                self.last_error = Some(e);
                None
            }
        };
        p.quads = frame.quads;
        p.cmds = frame.cmds;
        image
    }
}

/// Where frame `out` draws, in its points: its quads within their clips (None: nothing).
fn drawn_bounds(out: &FrameOutput) -> Option<Rect> {
    let mut bounds: Option<Rect> = None;
    for cmd in &out.cmds {
        let quads = out.quads.get(cmd.quads.start as usize..cmd.quads.end as usize).unwrap_or_default();
        for q in quads {
            let r = Rect::from_min_max(vec2(q.rect[0], q.rect[1]), vec2(q.rect[2], q.rect[3])).intersect(&cmd.clip);
            if r.width() > 0.0 && r.height() > 0.0 {
                bounds = Some(bounds.map_or(r, |b| b.union(&r)));
            }
        }
    }
    bounds
}

/// Whether a frame's input may change what the app shows (see `FabricArea::last_frame_had_input`).
fn had_input(input: &fabric_ui::UiInput) -> bool {
    let pressed = |b: &fabric_ui::ButtonState| b.pressed || b.released;
    !input.events.is_empty() || pressed(&input.primary) || pressed(&input.secondary) || input.wheel != Vec2::ZERO || input.other_presses > 0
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

    /// Runs GTK's main loop until `done`, waiting for what comes (the compositor's answers among
    /// it), for a bounded number of turns.
    fn pump_until(what: &str, done: impl Fn() -> bool) {
        for _ in 0..200_000 {
            if done() {
                return;
            }
            gtk::main_iteration();
        }
        panic!("never: {what}");
    }

    /// The area's surface and the window surface it's under.
    fn surfaces(area: &FabricArea) -> Option<(usize, usize)> {
        area.shared.presenter.borrow().as_ref().map(|p| (p.surface() as usize, p.parent() as usize))
    }

    /// On Wayland, frames are presented on the area's own surface: one each time the compositor
    /// is ready for one however often asked, none while nothing asks; asking GTK to draw the
    /// widget asks for one; a resize is presented at the new size; a drawer floated over the
    /// area is stacked over it; and a hidden area's surface goes once the window has painted
    /// over its place, and comes back when shown. Offscreen, frames are painted by cairo.
    /// A real window, on the session's display: skipped without Wayland or a GPU.
    fn frames_are_presented_on_a_surface_of_their_own_as_the_compositor_is_ready_for_them() {
        if gdk::Display::default().and_then(|d| Wayland::of(&d)).is_none() {
            println!("skipped: not a Wayland display");
            return;
        }
        let gpu = match Gpu::shared() {
            Ok(gpu) => gpu,
            Err(e) => {
                println!("skipped: {e}");
                return;
            }
        };
        let frames = Rc::new(Cell::new(0u32));
        let animating = Rc::new(Cell::new(false));
        let area = FabricArea::with_gpu(&gpu, {
            let animating = animating.clone();
            move |ui| {
                ui.label("Presented");
                if animating.get() {
                    ui.ctx().request_repaint_after(0.0);
                }
            }
        });
        area.on_output({
            let frames = frames.clone();
            move |_| frames.set(frames.get() + 1)
        });
        // A see-through drawer, its panel a strip that slides
        let slid = Rc::new(Cell::new(0.0f32));
        let drawer = FabricArea::with_gpu(&gpu, {
            let slid = slid.clone();
            move |ui| {
                let r = ui.max_rect();
                ui.paint_rect(Rect::from_min_size(vec2(r.min.x + slid.get(), r.min.y), vec2(30.0, r.height())), Color::rgb(0.2, 0.2, 0.3), 0.0);
            }
        });
        drawer.set_clear_color(Some(Color::TRANSPARENT));
        drawer.widget().set_size_request(60, -1);
        drawer.widget().set_hexpand(false);
        drawer.widget().set_halign(gtk::Align::Start);
        let overlay = gtk::Overlay::new();
        overlay.add(area.widget());
        overlay.add_overlay(drawer.widget());
        let window = gtk::Window::new(gtk::WindowType::Toplevel);
        window.set_accept_focus(false);
        window.set_focus_on_map(false);
        window.set_default_size(200, 100);
        window.add(&overlay);
        window.show_all();
        let shared = area.shared.clone();
        let settled = |shared: &Shared| shared.callback.borrow().is_none() && !shared.desync_after_paint.get() && !shared.idle_asked.get() && !shared.wanted.get();
        pump_until("shown on surfaces", || area.presents_with_gpu() && drawer.presents_with_gpu() && frames.get() > 0 && settled(&shared));

        // The drawer over the page, as GTK draws them
        let (page_surface, parent) = surfaces(&area).expect("presenting");
        let (drawer_surface, drawer_parent) = surfaces(&drawer).expect("presenting");
        assert_eq!(parent, drawer_parent, "both under the window's surface");
        assert_eq!(STACKED.with(|s| s.borrow().get(&parent).cloned()), Some(vec![page_surface, drawer_surface]));

        // Asked for five times: one frame, drawn once the input waiting is handled
        for _ in 0..5 {
            area.redraw();
        }
        assert!(shared.wanted.get() && shared.idle_asked.get(), "one frame asked for");
        pump_until("a frame presented", || !shared.wanted.get() && shared.callback.borrow().is_some());
        // Asked for again before the compositor is ready for it: drawn when it is, not before
        for _ in 0..3 {
            area.redraw();
        }
        assert!(shared.wanted.get() && !shared.idle_asked.get(), "waits for the compositor");
        let before = frames.get();
        pump_until("drawn once it's ready", || !shared.wanted.get());
        assert!(frames.get() > before);
        // Nothing asked: nothing drawn, and nothing waited for
        pump_until("idle", || settled(&shared));
        // Animating: each frame asks for the next, which waits for the compositor
        animating.set(true);
        area.redraw();
        let before = frames.get();
        pump_until("an animation's frame", || frames.get() > before && shared.callback.borrow().is_some());
        assert!(shared.wanted.get() && !shared.idle_asked.get(), "the next waits for the compositor");
        pump_until("its next frame", || frames.get() > before + 1);
        animating.set(false);
        pump_until("idle", || settled(&shared));

        // GTK asked to draw the widget
        let before = frames.get();
        area.widget().queue_draw();
        pump_until("a frame for GTK's draw", || frames.get() > before);
        pump_until("idle", || settled(&shared));

        // See-through: GTK leaves clear only the strip it draws, so what GTK draws under the rest
        // (a web view) shows; the strip sliding is presented with GTK's draw, which clears where
        // it is now
        let dshared = drawer.shared.clone();
        let cleared = dshared.cleared.get().expect("its strip left clear");
        assert_eq!((cleared.min.x, cleared.width()), (0.0, 30.0), "only the strip: {cleared:?}");
        dshared.presented.borrow_mut().clear();
        slid.set(20.0);
        drawer.redraw();
        pump_until("the strip presented where it slid", || dshared.cleared.get().is_some_and(|c| c.min.x == 20.0) && settled(&dshared));
        let presented = dshared.presented.borrow().clone();
        assert!(presented.first().is_some_and(|(by, _)| *by == By::Gtk), "with GTK's draw, not before it: {presented:?}");

        // Sized otherwise (a drawer's edge dragged): presented at its new size
        drawer.widget().set_size_request(90, -1);
        pump_until("presented at the new size", || {
            let (pixels, scale) = area_pixels(drawer.widget());
            drawer.widget().allocated_width() == 90 && dshared.presenter.borrow().as_ref().is_some_and(|p| !p.stale(pixels, scale)) && settled(&dshared)
        });

        // Sized otherwise by a paced frame's own output handler (as a drawer's edge dragged is): that frame, laid
        // out at the old size, isn't presented; GTK's draw at the new size presents one
        let widen = Rc::new(Cell::new(false));
        drawer.on_output({
            let (widen, widget) = (widen.clone(), drawer.widget().clone());
            move |_| {
                if widen.take() {
                    widget.set_size_request(130, -1);
                }
            }
        });
        dshared.presented.borrow_mut().clear();
        widen.set(true);
        drawer.redraw();
        pump_until("presented at the width its frame asked for", || {
            let (pixels, scale) = area_pixels(drawer.widget());
            drawer.widget().allocated_width() == 130 && dshared.presenter.borrow().as_ref().is_some_and(|p| !p.stale(pixels, scale)) && settled(&dshared)
        });
        let presented = dshared.presented.borrow().clone();
        assert!(!presented.contains(&(By::Paced, 90)), "the frame laid out at the old width isn't shown: {presented:?}");
        assert!(presented.contains(&(By::Gtk, 130)), "GTK's draw presents the new width: {presented:?}");

        // Hidden: its surface goes once the window has painted, not at once; shown again, it has one
        drawer.widget().hide();
        assert!(surfaces(&drawer).is_some(), "kept until the window has painted over it");
        pump_until("the hidden area's surface gone", || surfaces(&drawer).is_none());
        drawer.widget().show();
        pump_until("presenting again", || drawer.presents_with_gpu() && surfaces(&drawer).is_some());

        // Offscreen there's no surface: cairo paints
        let offscreen_frames = Rc::new(Cell::new(0u32));
        let offscreen = FabricArea::with_gpu(&gpu, |ui| {
            ui.label("Offscreen");
        });
        offscreen.on_output({
            let frames = offscreen_frames.clone();
            move |_| frames.set(frames.get() + 1)
        });
        let off = gtk::OffscreenWindow::new();
        off.set_default_size(100, 40);
        off.add(offscreen.widget());
        off.show_all();
        pump_until("an offscreen frame", || offscreen_frames.get() > 0);
        assert!(!offscreen.presents_with_gpu());
        // SAFETY: the test's own windows, not used after
        unsafe {
            window.destroy();
            off.destroy();
        }
    }

    /// A popup closed fades out, drawn in its widget but taking no input there (presses go
    /// through it to what's under it), and its widget goes once the fade has ended (stepped
    /// there through the frames' clock).
    fn a_closed_popup_fades_out_taking_no_input_then_its_widget_goes() {
        let open = Rc::new(Cell::new(true));
        let area = FabricArea::with_gpu(&Gpu::shared().expect("a GPU"), {
            let open = open.clone();
            move |ui| {
                let mut shown = open.get();
                crate::area::tests::dialog(ui, &mut shown);
                open.set(shown);
            }
        });
        let overlay = gtk::Overlay::new();
        overlay.add(area.widget());
        let window = gtk::OffscreenWindow::new();
        window.set_default_size(300, 200);
        window.add(&overlay);
        window.show_all();
        area.show_popups_over(Some(&overlay));
        let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 300, 200).unwrap();
        let draw = || {
            for _ in 0..4 {
                window.check_resize();
                while gtk::events_pending() {
                    gtk::main_iteration();
                }
                area.widget().draw(&cairo::Context::new(&surface).unwrap());
            }
        };
        let taking: Rc<dyn Fn() -> Vec<bool>> = Rc::new({
            let shared = area.shared.clone();
            move || shared.popups.borrow().as_ref().map(|p| p.shown.iter().map(|s| s.input.get()).collect()).unwrap_or_default()
        });
        draw();
        assert_eq!(taking(), vec![true], "open, it takes input");
        open.set(false);
        area.redraw();
        draw();
        assert_eq!(taking(), vec![false], "closed, it's drawn fading, taking none");
        // The fade's time passed, on the frames' clock
        area.shared.state.borrow_mut().start -= std::time::Duration::from_secs(2);
        area.redraw();
        draw();
        assert!(area.shared.popups.borrow().as_ref().is_some_and(|p| p.shown.is_empty()), "faded: its widget is gone");
        // SAFETY: the test's own window, not used after
        unsafe { window.destroy() };
    }

    /// Idle, areas painted by cairo draw no frames: once what they were asked has been drawn,
    /// nothing is left for GTK to draw, with a popup shown over the window, a see-through drawer
    /// floated over the page, and each area's output asking the other to draw again after a frame
    /// with input (as Task Proxy's window does; asking after every frame drew both for ever). A
    /// real window, its areas on a device of their own (`with_device`), so cairo paints them.
    fn an_idle_window_painted_by_cairo_draws_no_frames() {
        let gpu = Gpu::shared().expect("a GPU");
        let frames = Rc::new(Cell::new(0u32));
        let page = FabricArea::with_device(&gpu.device, &gpu.queue, |ui| {
            let mut open = true;
            crate::area::tests::dialog(ui, &mut open);
            ui.label("Page");
        });
        let drawer = FabricArea::with_device(&gpu.device, &gpu.queue, |ui| {
            let r = ui.max_rect();
            ui.paint_rect(Rect::from_min_size(r.min, vec2(r.width() / 2.0, r.height())), Color::rgb(0.2, 0.2, 0.3), 0.0);
        });
        drawer.set_clear_color(Some(Color::TRANSPARENT));
        drawer.widget().set_size_request(80, -1);
        drawer.widget().set_hexpand(false);
        drawer.widget().set_halign(gtk::Align::Start);
        for (a, b) in [(&page, &drawer), (&drawer, &page)] {
            let (this, other) = (a.downgrade(), b.downgrade());
            a.on_output({
                let frames = frames.clone();
                move |_| {
                    frames.set(frames.get() + 1);
                    if this.upgrade().is_some_and(|a| a.last_frame_had_input())
                        && let Some(other) = other.upgrade()
                    {
                        other.redraw();
                    }
                }
            });
        }
        let overlay = gtk::Overlay::new();
        overlay.add(page.widget());
        overlay.add_overlay(drawer.widget());
        let window = gtk::Window::new(gtk::WindowType::Toplevel);
        window.set_accept_focus(false);
        window.set_focus_on_map(false);
        window.set_default_size(320, 240);
        window.add(&overlay);
        window.show_all();
        page.show_popups_over(Some(&overlay));
        drawer.show_popups_over(Some(&overlay));
        // (The dialog grows in over its frames: stepped to its end on the frames' clock)
        page.shared.state.borrow_mut().start -= std::time::Duration::from_secs(5);
        pump_until("drawn, with the dialog over the window", || frames.get() > 1 && page.popup_widgets().iter().any(|(_, w)| w.allocated_width() > 1));
        assert!(!page.presents_with_gpu() && !drawer.presents_with_gpu(), "painted by cairo");
        // Counted in the window's refreshes: a tick callback keeps its frame clock going (drawing
        // nothing itself), and no area draws a frame over ten of them once settled
        let ticks = Rc::new(Cell::new(0u32));
        let tick = window.add_tick_callback({
            let ticks = ticks.clone();
            move |_, _| {
                ticks.set(ticks.get() + 1);
                glib::ControlFlow::Continue
            }
        });
        let mut idle = false;
        for _ in 0..5 {
            let (drawn, at) = (frames.get(), ticks.get());
            pump_until("ten refreshes", || ticks.get() >= at + 10);
            if frames.get() == drawn {
                idle = true;
                break;
            }
        }
        tick.remove();
        assert!(idle, "frames drawn while idle: {}", frames.get());
        // SAFETY: the test's own window, not used after
        unsafe { window.destroy() };
    }

    /// A dialog shown while `open`.
    pub(super) fn dialog(ui: &mut Ui, open: &mut bool) {
        fabric_ui::widgets::Dialog::new("Fading").modal(false).show(ui, open, |ui| {
            ui.label("Inside");
        });
    }

    /// GTK on one thread (it can be started on only one): each of its tests in turn.
    #[test]
    fn in_real_gtk_windows() {
        if let Err(e) = gtk::init() {
            println!("skipped: GTK couldn't start: {e}");
            return;
        }
        if let Err(e) = Gpu::shared() {
            println!("skipped: {e}");
            return;
        }
        a_closed_popup_fades_out_taking_no_input_then_its_widget_goes();
        an_idle_window_painted_by_cairo_draws_no_frames();
        frames_are_presented_on_a_surface_of_their_own_as_the_compositor_is_ready_for_them();
    }

    #[test]
    fn a_frame_has_input_with_keys_clicks_and_the_wheel_but_not_the_pointer_moving_alone() {
        let mut g = GtkInput::new();
        assert!(!had_input(&g.take(1.0)), "nothing");
        g.pointer_moved(10.0, 10.0);
        assert!(!had_input(&g.take(1.1)), "the pointer moving alone");
        g.button(1, true);
        assert!(had_input(&g.take(1.2)), "a press");
        g.button(1, false);
        assert!(had_input(&g.take(1.3)), "let go");
        g.scroll(Scroll::Down);
        assert!(had_input(&g.take(1.4)), "the wheel");
        let mark = g.key_pressed(b'a' as u32, 38, 0);
        g.key_filtered(mark, false, Some('a'));
        assert!(had_input(&g.take(1.5)), "a key");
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
