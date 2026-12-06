//! An area that is one narrow part of a window shows its popups over the rest of the window
//! (`FabricArea::show_popups_over`), each whole in a widget of its own where the frame placed it,
//! not cut off at the area's edges: clicks and typing there reach the popup's widgets, and a
//! press elsewhere in the window closes it.
//!
//! Real GTK in an offscreen window, so nothing shows on screen. It needs a display and a GPU:
//! without either it says so and checks nothing, as the offscreen renderer's tests do.

use fabric_gtk::FabricArea;
use fabric_ui::{FrameOutput, Rect, Role, Vec2, vec2};
use gtk::glib::translate::{ToGlibPtr, ToGlibPtrMut};
use gtk::prelude::*;
use gtk::{cairo, gdk};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// A GDK event of `kind` for `widget`'s window, from `device` (the pointer, or else the keyboard).
fn event(widget: &impl IsA<gtk::Widget>, kind: gdk::EventType, pointer: bool) -> gdk::Event {
    let mut e = gdk::Event::new(kind);
    let window = widget.as_ref().window().expect("realized");
    unsafe {
        let raw: *mut gdk::ffi::GdkEvent = e.to_glib_none_mut().0;
        // (The event holds its window: freeing it lets it go)
        (*raw).any.window = window.to_glib_full();
    }
    let seat = widget.as_ref().display().default_seat();
    if let Some(device) = seat.and_then(|s| if pointer { s.pointer() } else { s.keyboard() }) {
        e.set_device(Some(&device));
    }
    e
}

/// The primary button pressed or let go at `at` in `widget`.
fn button(widget: &impl IsA<gtk::Widget>, down: bool, at: Vec2) -> gdk::Event {
    let mut e = event(widget, if down { gdk::EventType::ButtonPress } else { gdk::EventType::ButtonRelease }, true);
    unsafe {
        let raw: *mut gdk::ffi::GdkEvent = e.to_glib_none_mut().0;
        (*raw).button.button = 1;
        (*raw).button.x = f64::from(at.x);
        (*raw).button.y = f64::from(at.y);
        if !down {
            (*raw).button.state = gdk::ModifierType::BUTTON1_MASK.bits();
        }
    }
    e
}

/// The pointer moved to `at` in `widget`.
fn motion(widget: &impl IsA<gtk::Widget>, at: Vec2) -> gdk::Event {
    let mut e = event(widget, gdk::EventType::MotionNotify, true);
    unsafe {
        let raw: *mut gdk::ffi::GdkEvent = e.to_glib_none_mut().0;
        (*raw).motion.x = f64::from(at.x);
        (*raw).motion.y = f64::from(at.y);
    }
    e
}

/// A press of the a key.
fn key_a(widget: &impl IsA<gtk::Widget>, down: bool) -> gdk::Event {
    let mut e = event(widget, if down { gdk::EventType::KeyPress } else { gdk::EventType::KeyRelease }, false);
    unsafe {
        let raw: *mut gdk::ffi::GdkEvent = e.to_glib_none_mut().0;
        (*raw).key.keyval = *gdk::keys::constants::a;
        (*raw).key.hardware_keycode = 38;
    }
    e
}

/// A click at `at` in `widget`, as it comes to that widget.
fn click(widget: &impl IsA<gtk::Widget>, at: Vec2) {
    let w = widget.as_ref();
    w.event(&motion(w, at));
    w.event(&button(w, true, at));
    w.event(&button(w, false, at));
}

#[derive(Default)]
struct App {
    chosen: usize,
    name: String,
    renaming: bool,
}

#[test]
fn a_popup_from_a_narrow_area_is_shown_whole_over_the_window_and_takes_clicks_and_keys() {
    if let Err(e) = gtk::init() {
        println!("skipped: GTK couldn't start: {e}");
        return;
    }
    let names: Vec<String> = (0..30).map(|i| format!("Option {i}")).collect();
    let app: Rc<RefCell<App>> = Rc::default();
    // A strip 40 points tall across the top of a window 300 tall, as a header is
    let strip = {
        let app = app.clone();
        FabricArea::new(move |ui| {
            let options: Vec<&str> = names.iter().map(String::as_str).collect();
            let mut app = app.borrow_mut();
            let app = &mut *app;
            ui.horizontal(|ui| {
                ui.combo("Pick", &mut app.chosen, &options);
                if ui.button("Rename").clicked() {
                    app.renaming = true;
                }
            });
            fabric_ui::widgets::Dialog::new("Rename").modal(false).show(ui, &mut app.renaming, |ui| {
                ui.text_edit(&mut app.name, "Name");
            });
        })
    };
    let strip = match strip {
        Ok(f) => f,
        Err(e) => {
            println!("skipped: {e}");
            return;
        }
    };
    let last: Rc<RefCell<FrameOutput>> = Rc::default();
    strip.on_output({
        let last = last.clone();
        move |out| *last.borrow_mut() = out.clone()
    });
    strip.widget().set_size_request(-1, 40);
    strip.widget().set_vexpand(false);
    // Below it, a page of the window's own, counting the presses it gets
    let page = gtk::DrawingArea::new();
    page.set_vexpand(true);
    page.set_can_focus(true);
    page.add_events(gdk::EventMask::BUTTON_PRESS_MASK);
    let page_presses = Rc::new(Cell::new(0));
    page.connect_button_press_event({
        let presses = page_presses.clone();
        move |_, _| {
            presses.set(presses.get() + 1);
            gtk::glib::Propagation::Stop
        }
    });
    let column = gtk::Box::new(gtk::Orientation::Vertical, 0);
    column.pack_start(strip.widget(), false, false, 0);
    column.pack_start(&page, true, true, 0);
    let overlay = gtk::Overlay::new();
    overlay.add(&column);
    let window = gtk::OffscreenWindow::new();
    window.set_default_size(400, 300);
    window.add(&overlay);
    window.show_all();
    strip.show_popups_over(Some(&overlay));
    let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 400, 300).unwrap();
    let settle = || {
        window.check_resize();
        while gtk::events_pending() {
            gtk::main_iteration();
        }
    };
    let draw = || {
        for _ in 0..4 {
            settle();
            strip.widget().draw(&cairo::Context::new(&surface).unwrap());
            settle();
        }
    };
    let find = |role: Role, label: &str| last.borrow().access.find(role, label).unwrap_or_else(|| panic!("no {role:?} {label}")).rect;
    draw();
    assert_eq!(strip.widget().allocated_height(), 40);

    // The dropdown opens below the strip, whole, in a widget of its own where the frame put it
    click(strip.widget(), find(Role::ComboBox, "Pick").center());
    draw();
    let shown = strip.popup_widgets();
    assert_eq!(shown.len(), 1, "the list, in a widget of its own");
    let (id, list) = shown[0].clone();
    let rect = last.borrow().popups.iter().find(|p| p.id == id).expect("drawn on its own").rect;
    assert!(rect.max.y > 60.0, "it reaches down past the strip: {rect:?}");
    let placed = |w: &gtk::DrawingArea| {
        let (x, y) = w.translate_coordinates(&overlay, 0, 0).expect("in the overlay");
        Rect::from_min_size(vec2(x as f32, y as f32), vec2(w.allocated_width() as f32, w.allocated_height() as f32))
    };
    let (sx, sy) = strip.widget().translate_coordinates(&overlay, 0, 0).unwrap();
    let at = placed(&list);
    assert!((at.min - (rect.min + vec2(sx as f32, sy as f32))).length() <= 1.0, "where the frame placed it: {at:?} for {rect:?}");
    assert!(at.width() >= rect.width().floor() && at.height() >= rect.height().floor(), "whole: {at:?} for {rect:?}");
    assert!(at.max.y > 40.0, "outside the strip");

    // A click on an option, on the list's own widget, picks it
    let option = find(Role::ListBoxOption, "Option 3");
    assert!(option.center().y > 40.0, "an option below the strip: {option:?}");
    click(&list, option.center() - rect.min);
    draw();
    assert_eq!(app.borrow().chosen, 3);
    assert!(strip.popup_widgets().is_empty(), "picking closes it");

    // Opened again, a press on the page below closes it, and the page still gets its press
    click(strip.widget(), find(Role::ComboBox, "Pick").center());
    draw();
    assert_eq!(strip.popup_widgets().len(), 1);
    let (_, list) = strip.popup_widgets()[0].clone();
    let list_at = placed(&list);
    let (_, py) = page.translate_coordinates(&overlay, 0, 0).unwrap();
    // (Clear of the list, in the page)
    let x = if list_at.max.x < 390.0 { 395.0 } else { 2.0 };
    let elsewhere = vec2(x, 250.0 - py as f32);
    for down in [true, false] {
        gtk::main_do_event(&mut button(&page, down, elsewhere));
    }
    draw();
    assert_eq!(page_presses.get(), 1, "the page has its press");
    assert!(strip.popup_widgets().is_empty(), "a press elsewhere closes it");
    assert_eq!(app.borrow().chosen, 3, "and picks nothing");

    // A dialog, larger than the strip, shown whole; a click in its field and a key typed there
    click(strip.widget(), find(Role::Button, "Rename").center());
    draw();
    let (id, dialog) = strip.popup_widgets().last().cloned().expect("the dialog shows");
    let rect = last.borrow().popups.iter().find(|p| p.id == id).expect("drawn on its own").rect;
    assert!(rect.height() > 40.0, "taller than the strip: {rect:?}");
    assert!(placed(&dialog).height() >= rect.height().floor());
    let field = find(Role::TextInput, "Name");
    page.grab_focus();
    click(&dialog, field.center() - rect.min);
    draw();
    assert!(strip.widget().is_focus(), "the area has the keys for the popup's field");
    strip.widget().event(&key_a(strip.widget(), true));
    strip.widget().event(&key_a(strip.widget(), false));
    draw();
    assert_eq!(app.borrow().name, "a", "typed into the dialog's field");

    // Popups shown in the area again: none in widgets of their own
    strip.show_popups_over(None);
    draw();
    assert!(strip.popup_widgets().is_empty());
}
