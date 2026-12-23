#![cfg(target_os = "linux")]
//! A file dragged to the window's edge (`Ui::drag_files_out`) goes on as the system's own drag:
//! another window that takes files, over this one, is given the file where it's let go, and the
//! widget it was dragged by is let go of, so it can be dragged again.
//!
//! Real windows on the checks' own display, with its own pointer.

use fabric_gtk::FabricArea;
use fabric_gtk::gtk::prelude::*;
use fabric_gtk::gtk::{self, gdk};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Lets GTK go on until `done`, for `ms` at most; whether it was.
fn wait(ms: u64, done: impl Fn() -> bool) -> bool {
    let until = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < until {
        while gtk::events_pending() {
            gtk::main_iteration();
        }
        if done() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    done()
}

#[test]
fn a_file_dragged_to_the_windows_edge_is_dropped_in_another_window() {
    fabric_ui_e2e::start_gtk();
    let mut pointer = fabric_ui_e2e::Pointer::new();
    let file = PathBuf::from("/files/a photo é.png");
    let held = Rc::new(Cell::new(false));
    let area = {
        let (file, held) = (file.clone(), held.clone());
        FabricArea::new(move |ui| {
            let all = ui.max_rect();
            let id = ui.make_id("file");
            let r = ui.interact(all, id, fabric_ui::Sense::DRAG);
            held.set(r.is_pointer_down);
            if ui.drag_source(&r, 1u32) {
                ui.drag_files_out(vec![file.clone()]);
            }
        })
    }
    .expect("a GPU");
    let from = gtk::Window::new(gtk::WindowType::Toplevel);
    from.set_decorated(false);
    from.add(area.widget());
    from.fullscreen();
    from.show_all();
    assert!(wait(5000, || area.widget().allocated_width() >= 1200), "shown over the whole display");

    // The other window, as a chat's: over it, taking files
    let to = gtk::Window::new(gtk::WindowType::Toplevel);
    to.set_default_size(300, 300);
    to.set_transient_for(Some(&from));
    let taker = gtk::EventBox::new();
    let over = Rc::new(Cell::new(false));
    let got: Rc<RefCell<Vec<String>>> = Rc::default();
    taker.drag_dest_set(gtk::DestDefaults::ALL, &[gtk::TargetEntry::new("text/uri-list", gtk::TargetFlags::empty(), 0)], gdk::DragAction::COPY);
    taker.connect_drag_motion({
        let over = over.clone();
        move |_, _, _, _, _| {
            over.set(true);
            true
        }
    });
    taker.connect_drag_data_received({
        let got = got.clone();
        move |_, _, _, _, data, _, _| got.borrow_mut().extend(data.uris().iter().map(ToString::to_string))
    });
    to.add(&taker);
    to.show_all();
    wait(500, || false);

    // (Twice: the first drag leaves nothing held)
    for time in 1..=2 {
        over.set(false);
        got.borrow_mut().clear();
        // To the display's corner, wherever it was, then pressed a little in from it
        pointer.move_by(-5000.0, -5000.0);
        pointer.move_by(20.0, 20.0);
        wait(100, || false);
        pointer.button(true);
        assert!(wait(2000, || held.get()), "drag {time}: pressed");
        for _ in 0..4 {
            pointer.move_by(10.0, 5.0);
            wait(20, || false);
        }
        assert!(held.get());
        pointer.move_by(-5000.0, 0.0);
        assert!(wait(2000, || !held.get()), "drag {time}: handed to the system at the edge");
        wait(100, || false);
        // Across the display until it's over the other window, in its middle
        pointer.move_by(0.0, 360.0);
        for _ in 0..60 {
            pointer.move_by(20.0, 0.0);
            if wait(20, || over.get()) {
                break;
            }
        }
        assert!(over.get(), "drag {time}: over the other window");
        pointer.move_by(40.0, 0.0);
        wait(50, || false);
        pointer.button(false);
        assert!(wait(3000, || !got.borrow().is_empty()), "drag {time}: dropped");
        assert_eq!(*got.borrow(), vec!["file:///files/a%20photo%20%C3%A9.png".to_string()]);
        wait(300, || false);
    }
}
