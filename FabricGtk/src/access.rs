//! Screen readers for an area (the `accesskit` feature): each frame's accessibility tree goes to
//! AT-SPI through AccessKit's Unix adapter, as `fabric_ui::winit_input::AccessKitWinit` sends a
//! winit window's, and a screen reader's requests come back into the area's input. The adapter is
//! the area's window's to AT-SPI: an application of its own beside what GTK's ATK bridge shows of
//! the window. Where the window is (`convert::window_bounds`) is worked out with GTK out of the
//! way, which the unit tests check; the bridge itself is checked over a real AT-SPI bus by Fabric
//! UI's end-to-end tests.

use crate::area::FabricArea;
use crate::area::WeakFabricArea;
use fabric_ui::access_bridge::AccessBridge;
use fabric_ui::{FrameOutput, Vec2};
use gtk::prelude::*;
use gtk::{gdk, glib};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

/// An area's bridge: AccessKit's adapter and what it shares with the frames.
pub(crate) struct ScreenReader {
    adapter: accesskit_unix::Adapter,
    bridge: AccessBridge,
    id: u64,
}

thread_local! {
    /// The areas with a bridge, by their bridge's number: a screen reader's request, heard on
    /// AccessKit's thread, wakes the area it's for on GTK's (which holds the areas).
    static BRIDGED: RefCell<HashMap<u64, WeakFabricArea>> = RefCell::new(HashMap::new());
}

static NEXT: AtomicU64 = AtomicU64::new(1);

impl ScreenReader {
    /// A bridge for `area`, which must be on GTK's thread (its main context's).
    pub(crate) fn new(area: &FabricArea) -> ScreenReader {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        BRIDGED.with(|b| b.borrow_mut().insert(id, area.downgrade()));
        let context = glib::MainContext::default();
        let bridge = AccessBridge::new(move || context.invoke(move || wake(id)));
        let adapter = accesskit_unix::Adapter::new(bridge.handler(), bridge.handler(), bridge.handler());
        ScreenReader { adapter, bridge, id }
    }

    /// Sends a frame's tree, when a screen reader is listening. `origin` is where the area is in
    /// its window, in points.
    pub(crate) fn update(&mut self, out: &FrameOutput, pixels_per_point: f32, origin: Vec2) {
        let bridge = &self.bridge;
        self.adapter.update_if_active(|| bridge.tree(out, pixels_per_point, origin));
    }

    /// Whether the area's window is the one with keyboard focus (a screen reader follows focus
    /// only in that one).
    pub(crate) fn window_focused(&mut self, focused: bool) {
        self.adapter.update_window_focus_state(focused);
    }

    /// Where the area's window is on the screen, its frame included and not, in pixels.
    pub(crate) fn window_bounds(&mut self, (outer, inner): (accesskit::Rect, accesskit::Rect)) {
        self.adapter.set_root_window_bounds(outer, inner);
    }
}

impl Drop for ScreenReader {
    fn drop(&mut self) {
        let id = self.id;
        let _ = BRIDGED.try_with(|b| b.borrow_mut().remove(&id));
    }
}

/// On GTK's thread: the screen reader's requests for bridged area `id` into its input (each asks
/// for a frame), or a frame to send the first tree when one has just started listening.
fn wake(id: u64) {
    let Some(area) = BRIDGED.with(|b| b.borrow().get(&id).and_then(WeakFabricArea::upgrade)) else { return };
    let requests = area.screen_reader_requests();
    if requests.is_empty() {
        area.redraw();
    }
    for r in requests {
        area.access_request(r);
    }
}

impl ScreenReader {
    /// The requests waiting for a frame.
    pub(crate) fn take_requests(&self) -> Vec<fabric_ui::AccessRequest> {
        self.bridge.take_requests()
    }
}

/// `toplevel`'s bounds on the screen, once it has a GDK window.
pub(crate) fn window_bounds(toplevel: &gtk::Widget) -> Option<(accesskit::Rect, accesskit::Rect)> {
    let window: gdk::Window = toplevel.window()?;
    let (_, x, y) = window.origin();
    let f = window.frame_extents();
    let (outer, inner) = crate::convert::window_bounds((x, y), (f.x(), f.y(), f.width(), f.height()), (window.width(), window.height()), window.scale_factor());
    let rect = |r: [f64; 4]| accesskit::Rect::new(r[0], r[1], r[2], r[3]);
    Some((rect(outer), rect(inner)))
}
