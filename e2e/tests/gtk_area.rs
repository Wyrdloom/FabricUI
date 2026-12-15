#![cfg(target_os = "linux")]
//! `FabricArea`'s checks that need its insides (`fabric_gtk::e2e`), in real GTK windows on this
//! computer's display with its GPU: a closed popup fading out taking no input, an idle window
//! painted by cairo drawing no frames, an area painting in its window over the widget under it, and frames presented on a Wayland surface of the area's own
//! as the compositor is ready for them. What the area decides is also checked without GTK, in
//! fabric_gtk's unit tests (`frames`, `waiting`).

use fabric_gtk::{Gpu, e2e};

/// GTK on one thread (it can be started on only one): each check in turn. It fails without a
/// display, a GPU, or (for the last) Wayland.
#[test]
fn in_real_gtk_windows() {
    fabric_ui_e2e::start_gtk();
    Gpu::shared().expect("a GPU");
    e2e::a_closed_popup_fades_out_taking_no_input_then_its_widget_goes();
    e2e::an_idle_window_painted_by_cairo_draws_no_frames();
    e2e::an_area_painting_in_its_window_is_over_the_widget_under_it();
    e2e::frames_are_presented_on_a_surface_of_their_own_as_the_compositor_is_ready_for_them();
}
