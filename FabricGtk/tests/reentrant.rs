//! GTK signals that come while the UI's frame runs (the app moving GTK's focus, sending an event,
//! drawing, or calling the area's own methods from inside it) never find the area's state held
//! (a panic inside a GTK handler aborts the app): they wait for the frame to end, and then go
//! on in the order they came.
//!
//! Real GTK in an offscreen window, so nothing shows on screen. It needs a display and a GPU:
//! without either it says so and checks nothing, as the offscreen renderer's tests do.

use fabric_gtk::FabricArea;
use gtk::glib::translate::{ToGlibPtr, ToGlibPtrMut};
use gtk::prelude::*;
use gtk::{cairo, gdk};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// A GDK event of `kind` for `widget`'s window.
fn event(widget: &gtk::DrawingArea, kind: gdk::EventType) -> gdk::Event {
    let mut e = gdk::Event::new(kind);
    let window = widget.window().expect("realized");
    unsafe {
        let raw: *mut gdk::ffi::GdkEvent = e.to_glib_none_mut().0;
        // (The event holds its window: freeing it lets it go)
        (*raw).any.window = window.to_glib_full();
    }
    if let Some(keyboard) = widget.display().default_seat().and_then(|s| s.keyboard()) {
        e.set_device(Some(&keyboard));
    }
    e
}

fn focus_change(widget: &gtk::DrawingArea, coming: bool) -> gdk::Event {
    let mut e = event(widget, gdk::EventType::FocusChange);
    unsafe {
        let raw: *mut gdk::ffi::GdkEvent = e.to_glib_none_mut().0;
        (*raw).focus_change.in_ = coming as i16;
    }
    e
}

/// A press of the a key.
fn key_a(widget: &gtk::DrawingArea) -> gdk::Event {
    let mut e = event(widget, gdk::EventType::KeyPress);
    unsafe {
        let raw: *mut gdk::ffi::GdkEvent = e.to_glib_none_mut().0;
        (*raw).key.keyval = *gdk::keys::constants::a;
        (*raw).key.hardware_keycode = 38;
    }
    e
}

#[test]
fn signals_that_come_while_a_frame_runs_wait_for_it_and_go_on_in_order() {
    if let Err(e) = gtk::init() {
        println!("skipped: GTK couldn't start: {e}");
        return;
    }
    let area: Rc<RefCell<Option<(gtk::DrawingArea, FabricArea)>>> = Rc::default();
    let text = Rc::new(RefCell::new(String::new()));
    let frames = Rc::new(Cell::new(0));
    let fabric = {
        let (area, text, frames) = (area.clone(), text.clone(), frames.clone());
        FabricArea::new(move |ui| {
            frames.set(frames.get() + 1);
            let r = ui.text_edit(&mut text.borrow_mut(), "");
            if frames.get() == 1 {
                ui.ctx().request_focus(r.id);
            }
            if frames.get() != 3 {
                return;
            }
            let Some((widget, fabric)) = area.borrow().clone() else { return };
            // Focus leaves the area and comes back, as when the app moves GTK's focus
            widget.send_focus_change(&focus_change(&widget, false));
            widget.send_focus_change(&focus_change(&widget, true));
            // A key comes, then the app draws the area and calls its own methods
            widget.event(&key_a(&widget));
            let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 10, 10).unwrap();
            widget.draw(&cairo::Context::new(&surface).unwrap());
            fabric.set_clear_color(None);
            let _ = fabric.last_frame_ms();
            let _ = fabric.last_error();
        })
    };
    let fabric = match fabric {
        Ok(f) => f,
        Err(e) => {
            println!("skipped: {e}");
            return;
        }
    };
    let window = gtk::OffscreenWindow::new();
    window.set_default_size(200, 60);
    window.add(fabric.widget());
    window.show_all();
    *area.borrow_mut() = Some((fabric.widget().clone(), fabric.clone()));
    let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 200, 60).unwrap();
    let draw = || {
        fabric.widget().draw(&cairo::Context::new(&surface).unwrap());
        while gtk::events_pending() {
            gtk::main_iteration();
        }
    };
    // (Until the key sent in frame 3 has had frames enough to be typed)
    for _ in 0..8 {
        draw();
    }
    assert!(frames.get() >= 6, "frames ran: {}", frames.get());
    assert_eq!(*text.borrow(), "a", "the key sent while frame 3 ran is typed after it");
}
