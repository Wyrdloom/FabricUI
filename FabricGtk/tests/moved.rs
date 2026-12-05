//! A widget GTK places elsewhere in its window (as a drawer sized by its own edge grows from the
//! side it's dragged by) has the pointer, which stayed, where it is in the window: the frames
//! drawn before the next motion event don't have it at its old place in the widget.
//!
//! Real GTK in an offscreen window, so nothing shows on screen. It needs a display and a GPU:
//! without either it says so and checks nothing, as the offscreen renderer's tests do.

use fabric_gtk::FabricArea;
use fabric_ui::{Vec2, vec2};
use gtk::glib::translate::{ToGlibPtr, ToGlibPtrMut};
use gtk::prelude::*;
use gtk::{cairo, gdk};
use std::cell::Cell;
use std::rc::Rc;

/// The pointer moved to `(x, y)` in `widget`.
fn motion(widget: &gtk::DrawingArea, x: f64, y: f64) -> gdk::Event {
    let mut e = gdk::Event::new(gdk::EventType::MotionNotify);
    let window = widget.window().expect("realized");
    unsafe {
        let raw: *mut gdk::ffi::GdkEvent = e.to_glib_none_mut().0;
        // (The event holds its window: freeing it lets it go)
        (*raw).motion.window = window.to_glib_full();
        (*raw).motion.x = x;
        (*raw).motion.y = y;
    }
    if let Some(pointer) = widget.display().default_seat().and_then(|s| s.pointer()) {
        e.set_device(Some(&pointer));
    }
    e
}

#[test]
fn the_pointer_stays_where_it_is_in_the_window_when_the_widget_is_placed_elsewhere() {
    if let Err(e) = gtk::init() {
        println!("skipped: GTK couldn't start: {e}");
        return;
    }
    let seen: Rc<Cell<Option<Vec2>>> = Rc::default();
    let fabric = {
        let seen = seen.clone();
        FabricArea::new(move |ui| seen.set(ui.pointer()))
    };
    let fabric = match fabric {
        Ok(f) => f,
        Err(e) => {
            println!("skipped: {e}");
            return;
        }
    };
    // The area beside a spacer, which pushes it along as it's sized
    let spacer = gtk::DrawingArea::new();
    spacer.set_size_request(100, 60);
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    row.pack_start(&spacer, false, false, 0);
    row.pack_start(fabric.widget(), true, true, 0);
    let window = gtk::OffscreenWindow::new();
    window.set_default_size(300, 60);
    window.add(&row);
    window.show_all();
    let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 300, 60).unwrap();
    let settle = || {
        // (Placed again now, as the window's frame clock would)
        window.check_resize();
        while gtk::events_pending() {
            gtk::main_iteration();
        }
    };
    let draw = || {
        settle();
        fabric.widget().draw(&cairo::Context::new(&surface).unwrap());
        settle();
    };
    draw();
    fabric.widget().event(&motion(fabric.widget(), 30.0, 10.0));
    draw();
    assert_eq!(seen.get(), Some(vec2(30.0, 10.0)));
    // The area moved 40 points left in the window, the pointer staying: 40 further into it
    spacer.set_size_request(60, 60);
    for _ in 0..4 {
        draw();
    }
    assert_eq!(fabric.widget().allocation().x(), 60, "placed again");
    assert_eq!(seen.get(), Some(vec2(70.0, 10.0)));
}
