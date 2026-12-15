//! # Fabric GTK
//!
//! Fabric UI in a GTK 3 window, for Linux. A webview can't be a child of a winit window on
//! Wayland, and gets no keys in one on X11, so an app with both (Task Proxy's hybrid window) puts
//! them in a GTK window instead: [`FabricArea`] is a GTK widget that draws Fabric UI frames with
//! wgpu, and turns GTK's pointer, key, scroll, focus and input method events into Fabric UI's
//! `UiInput`, as `fabric_ui::winit_input` does for winit. On Wayland each area presents its frames
//! straight from the GPU on a subsurface of its own under the window's surface, paced by the
//! compositor's frame callbacks (the monitor's rate while the UI animates, none while idle); GTK
//! leaves the area's place in the window clear, so what it draws over the area (popups, web
//! views, drawers) stays above it. Elsewhere (X11, an offscreen window, no GPU surface, or
//! `FABRIC_GTK_PRESENT=cairo`) frames are read back into an image cairo paints.
//!
//! ```ignore
//! gtk::init()?;
//! let mut name = String::new();
//! let area = fabric_gtk::FabricArea::new(move |ui| {
//!     ui.text_edit(&mut name, "Name");
//! })?;
//! let window = gtk::Window::new(gtk::WindowType::Toplevel);
//! window.add(area.widget());
//! window.show_all();
//! gtk::main();
//! ```
//!
//! With the `accesskit` feature, `FabricArea::enable_screen_readers` gives screen readers (Orca)
//! each frame's accessibility tree over AT-SPI, through AccessKit's Unix adapter, as
//! `fabric_ui::winit_input::AccessKitWinit` does for a winit window.
//!
//! An area that is one part of a window (a nav beside a page, each an area) shows its popups
//! over the rest of the window with `FabricArea::show_popups_over`, each in a widget of its own
//! in a layer of a window-wide `gtk::Overlay`, rather than cut off at its own edges. Widgets of an
//! app's own placed over an area (web views in a page) go in a layer from `layer_over`, which gives
//! them the pointer where they show and lets it through everywhere else.
//!
//! GTK is only on Linux, so on other systems the crate has only [`convert`] and [`GtkInput`]
//! (plain functions over GDK's numbers). Apps add it as a Linux dependency of their own. The
//! `gtk` feature (on by default) is the area itself; without it the crate builds with no GTK
//! installed, which is how its unit tests run (`cargo test -p fabric_gtk --no-default-features`).
//! What the area decides is in GTK-free modules those tests check, and the checks in real GTK
//! windows are Fabric UI's end-to-end tests (the `fabric_ui_e2e` crate).

#[cfg(all(target_os = "linux", feature = "accesskit"))]
mod access;
pub mod convert;
mod frames;
mod input;
mod waiting;
#[cfg(all(target_os = "linux", feature = "gtk"))]
mod area;
#[cfg(all(target_os = "linux", feature = "gtk"))]
mod gpu;
#[cfg(all(target_os = "linux", feature = "gtk"))]
mod layer;
#[cfg(all(target_os = "linux", feature = "gtk"))]
mod present;
#[cfg(all(target_os = "linux", feature = "gtk"))]
mod wayland;

#[cfg(all(target_os = "linux", feature = "gtk"))]
pub use area::{FabricArea, WeakFabricArea};
#[cfg(all(target_os = "linux", feature = "gtk"))]
pub use gpu::Gpu;
#[cfg(all(target_os = "linux", feature = "gtk"))]
pub use layer::layer_over;
pub use input::{GtkInput, KeyMark};
#[cfg(all(target_os = "linux", feature = "gtk"))]
pub use gtk;

/// Checks of the area's insides in real GTK windows, for Fabric UI's end-to-end tests (the
/// `fabric_ui_e2e` crate, with the `e2e` feature). Not part of the API.
#[cfg(all(target_os = "linux", feature = "e2e"))]
#[doc(hidden)]
pub mod e2e {
    pub use crate::area::e2e::*;
}
