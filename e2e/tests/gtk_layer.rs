#![cfg(target_os = "linux")]
//! Widgets in a layer over an area (`fabric_gtk::layer_over`) get the pointer where they show,
//! what's inside them where it is, and the rest of the layer lets it through: a page's web view,
//! its dev tools a window inside the view's.
//!
//! A real GTK window on the checks' own display, its pointer moved there (`fabric_ui_e2e::Pointer`):
//! it needs KWin, and fails without it.

use fabric_gtk::gtk;
use fabric_gtk::gtk::prelude::*;
use fabric_gtk::gtk::{gdk, glib};
use fabric_ui_e2e::Pointer;
use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Where the pointer last was: the widget that got it, and the place in the window.
type Seen = Rc<Cell<Option<(&'static str, (f64, f64))>>>;

/// A widget with a window of its own, `w` by `h`, telling `seen` by `name` when the pointer is in it.
fn part(name: &'static str, w: i32, h: i32, seen: &Seen) -> gtk::EventBox {
    let part = gtk::EventBox::new();
    part.set_size_request(w, h);
    part.add_events(gdk::EventMask::POINTER_MOTION_MASK);
    let seen = seen.clone();
    part.connect_motion_notify_event(move |_, e| {
        // (The window's surface is at the place the root's are measured from, on Wayland)
        seen.set(Some((name, e.root())));
        glib::Propagation::Stop
    });
    part
}

/// The main loop run until `done`, woken every so often to look at the time.
fn pump(wait: Duration, done: impl Fn() -> bool) -> bool {
    let wake = glib::timeout_add_local(Duration::from_millis(20), || glib::ControlFlow::Continue);
    let until = Instant::now() + wait;
    while !done() && Instant::now() < until {
        gtk::main_iteration();
    }
    wake.remove();
    done()
}

#[test]
fn a_layers_widgets_and_whats_inside_them_get_the_pointer_where_they_are() {
    let mut pointer = Pointer::new();
    fabric_ui_e2e::start_gtk();
    let seen = Seen::default();
    let overlay = gtk::Overlay::new();
    overlay.add(&part("page", 10, 10, &seen));
    let layer = fabric_gtk::layer_over(&overlay);
    // The view at (70, 200), its dev tools along its bottom
    let view = part("view", 600, 400, &seen);
    let inside = gtk::Fixed::new();
    inside.put(&part("dev tools", 600, 100, &seen), 0, 300);
    view.add(&inside);
    layer.put(&view, 70, 200);
    let laid_out = Rc::new(Cell::new(0));
    layer.connect_size_allocate({
        let laid_out = laid_out.clone();
        move |_, _| laid_out.set(laid_out.get() + 1)
    });
    let window = gtk::Window::new(gtk::WindowType::Toplevel);
    window.set_decorated(false);
    window.fullscreen();
    window.add(&overlay);
    window.show_all();

    // What's at a place in the window: the pointer moved there from where it last was
    let mut at = |x: f64, y: f64| -> &'static str {
        let until = Instant::now() + Duration::from_secs(60);
        loop {
            let from = seen.get().map(|(_, p)| p);
            match from {
                Some((px, py)) if (px - x).abs() < 1.0 && (py - y).abs() < 1.0 => return seen.get().expect("just seen").0,
                Some((px, py)) => pointer.move_by(x - px, y - py),
                // (Not in the window yet, as it opens)
                None => pointer.move_by(1.0, 1.0),
            }
            pump(Duration::from_millis(500), || seen.get().map(|(_, p)| p) != from);
            assert!(Instant::now() < until, "the pointer never came to {x},{y}: last {:?}", seen.get());
        }
    };
    // Down the window through the view, and beside it
    let found: Vec<_> = [100.0, 250.0, 350.0, 450.0, 550.0, 650.0].map(|y| at(300.0, y)).into();
    assert_eq!(found, ["page", "view", "view", "view", "dev tools", "page"]);
    assert_eq!((at(30.0, 350.0), at(800.0, 350.0)), ("page", "page"), "beside it");

    // Done, and the layer laid out again after it
    let then = |what: &dyn Fn()| {
        let before = laid_out.get();
        what();
        assert!(pump(Duration::from_secs(60), || laid_out.get() > before), "never laid out again");
    };
    // Moved, as its page scrolls
    then(&|| layer.move_(&view, 70, 100));
    assert_eq!([150.0, 250.0, 350.0, 450.0, 550.0].map(|y| at(300.0, y)), ["view", "view", "view", "dev tools", "page"], "where it moved");

    // Hidden, as its page scrolls it partly out of sight: what's under it gets the pointer again
    then(&|| view.hide());
    assert_eq!([150.0, 450.0].map(|y| at(300.0, y)), ["page"; 2], "hidden");
    then(&|| view.show());
    assert_eq!([150.0, 450.0].map(|y| at(300.0, y)), ["view", "dev tools"], "shown again");
    // SAFETY: the test's own window, not used after
    unsafe { window.destroy() };
}
