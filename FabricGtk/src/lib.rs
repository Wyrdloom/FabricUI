//! # Fabric GTK
//!
//! Fabric UI in a GTK 3 window, for Linux. A webview can't be a child of a winit window on
//! Wayland, and gets no keys in one on X11, so an app with both (Task Proxy's hybrid window) puts
//! them in a GTK window instead: [`FabricArea`] is a GTK widget that draws Fabric UI frames with
//! wgpu into an image (`fabric_ui::OffscreenRenderer`) and paints it with cairo, about 2 ms a
//! frame, and turns GTK's pointer, key, scroll, focus and input method events into Fabric UI's
//! `UiInput`, as `fabric_ui::winit_input` does for winit.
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
//! GTK is only on Linux, so on other systems the crate has only [`convert`] and [`GtkInput`]
//! (plain functions over GDK's numbers). Apps add it as a Linux dependency of their own.

pub mod convert;
mod input;
#[cfg(target_os = "linux")]
mod area;

#[cfg(target_os = "linux")]
pub use area::FabricArea;
pub use input::{GtkInput, KeyMark};
#[cfg(target_os = "linux")]
pub use gtk;
