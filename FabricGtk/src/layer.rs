//! A layer over part of a window holding other widgets where an app places them ([`layer_over`]).

use gtk::prelude::*;
use gtk::{cairo, gdk};

/// A layer over everything in `overlay`, for widgets placed (`gtk::Fixed`'s `put` and `move_`)
/// over what an area draws there, as web views in a page. The pointer reaches its widgets shown,
/// everything inside them included, and where none is it goes through to what's under the layer.
///
/// Not a pass-through child of the overlay (`set_overlay_pass_through`), which does only part of
/// that: GDK looks for a window inside a pass-through window's child at the wrong place, off by
/// where the child is in it. A web view's dev tools, a window inside the view's, took the pointer
/// in a part of the site they weren't at, where nothing then answered, and got none where they
/// were (2026-12-15).
pub fn layer_over(overlay: &gtk::Overlay) -> gtk::Fixed {
    let layer = gtk::Fixed::new();
    // (Placing, sizing, showing and hiding a widget in it all have GTK lay the layer out again)
    layer.connect_size_allocate(|layer, _| take_input_at_widgets(layer));
    layer.connect_map(take_input_at_widgets);
    overlay.add_overlay(&layer);
    layer.show();
    layer
}

/// Has the layer's window, which the overlay gives it, take the pointer only where its widgets show.
fn take_input_at_widgets(layer: &gtk::Fixed) {
    let Some(window) = layer.window() else { return };
    // Unrealized in between, it would be the overlay's own window: never shape that
    if layer.parent().and_then(|p| p.window()).is_none_or(|parent| parent == window) {
        return;
    }
    let region = cairo::Region::create();
    for child in layer.children().iter().filter(|c| c.is_visible()) {
        let at: gdk::Rectangle = child.allocation();
        let _ = region.union_rectangle(&cairo::RectangleInt::new(at.x(), at.y(), at.width(), at.height()));
    }
    window.input_shape_combine_region(&region, 0, 0);
}
