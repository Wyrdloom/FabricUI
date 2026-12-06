//! A popup shown in a widget of its own (`FabricArea::show_popups_over`) that's dragged by a part
//! of itself (a panel moved by its header) stays under the pointer at the place it was taken by,
//! however the pointer moves: GTK gives the pointer in the popup widget's points, from where that
//! widget is now, which is where the frames put it only once GTK has placed it again, and the
//! pointer, which stayed, is elsewhere in a widget that moved. (Before, the panel chased the
//! pointer: each frame drawn before the next motion moved it on by as much again, and it jumped
//! about the window while dragged.)
//!
//! Real GTK in an offscreen window, so nothing shows on screen. It needs a display and a GPU:
//! without either it says so and checks nothing, as the offscreen renderer's tests do.

use fabric_gtk::FabricArea;
use fabric_ui::{Rect, Role, Sense, Vec2, vec2};
use gtk::glib::translate::{ToGlibPtr, ToGlibPtrMut};
use gtk::prelude::*;
use gtk::{cairo, gdk};
use std::cell::Cell;
use std::rc::Rc;

/// A GDK pointer event of `kind` for `widget`'s window at `at`, with the primary button held.
fn pointer(widget: &impl IsA<gtk::Widget>, kind: gdk::EventType, at: Vec2) -> gdk::Event {
    let mut e = gdk::Event::new(kind);
    let window = widget.as_ref().window().expect("realized");
    unsafe {
        let raw: *mut gdk::ffi::GdkEvent = e.to_glib_none_mut().0;
        // (The event holds its window: freeing it lets it go)
        (*raw).any.window = window.to_glib_full();
        if kind == gdk::EventType::MotionNotify {
            (*raw).motion.x = f64::from(at.x);
            (*raw).motion.y = f64::from(at.y);
            (*raw).motion.state = gdk::ModifierType::BUTTON1_MASK.bits();
        } else {
            (*raw).button.button = 1;
            (*raw).button.x = f64::from(at.x);
            (*raw).button.y = f64::from(at.y);
            if kind == gdk::EventType::ButtonRelease {
                (*raw).button.state = gdk::ModifierType::BUTTON1_MASK.bits();
            }
        }
    }
    if let Some(device) = widget.as_ref().display().default_seat().and_then(|s| s.pointer()) {
        e.set_device(Some(&device));
    }
    e
}

/// The panel: where it is, and where it was taken by.
#[derive(Default)]
struct Panel {
    at: Cell<Vec2>,
    grab: Cell<Option<Vec2>>,
}

#[test]
fn a_popup_dragged_by_its_header_stays_under_the_pointer() {
    if let Err(e) = gtk::init() {
        println!("skipped: GTK couldn't start: {e}");
        return;
    }
    let panel = Rc::new(Panel { at: Cell::new(vec2(40.0, 40.0)), grab: Cell::new(None) });
    let area = {
        let panel = panel.clone();
        FabricArea::new(move |ui| {
            let rect = Rect::from_min_size(panel.at.get(), vec2(200.0, 120.0));
            ui.floating_area("panel", rect, |ui| {
                let header = Rect::from_min_size(rect.min, vec2(rect.width(), 30.0));
                let id = ui.make_id("header");
                let r = ui.interact(header, id, Sense::DRAG);
                ui.access(&r, Role::Button, "Move");
                let p = ui.pointer();
                if r.pressed {
                    panel.grab.set(p.map(|p| p - rect.min));
                }
                if r.is_pointer_down
                    && let (Some(p), Some(g)) = (p, panel.grab.get())
                {
                    panel.at.set(p - g);
                }
                if !r.is_pointer_down {
                    panel.grab.set(None);
                }
            });
        })
    };
    let area = match area {
        Ok(a) => a,
        Err(e) => {
            println!("skipped: {e}");
            return;
        }
    };
    let overlay = gtk::Overlay::new();
    overlay.add(area.widget());
    let window = gtk::OffscreenWindow::new();
    window.set_default_size(600, 400);
    window.add(&overlay);
    window.show_all();
    area.show_popups_over(Some(&overlay));
    let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 600, 400).unwrap();
    let settle = || {
        // (Placed again now, as the window's frame clock would)
        window.check_resize();
        while gtk::events_pending() {
            gtk::main_iteration();
        }
    };
    let frame = || area.widget().draw(&cairo::Context::new(&surface).unwrap());
    for _ in 0..3 {
        settle();
        frame();
    }
    settle();
    let (_, widget) = area.popup_widgets().first().cloned().expect("the panel, in a widget of its own");
    // Where the popup's widget is now in the overlay (the area fills it, so in the area's points too)
    let placed = || {
        let (x, y) = widget.translate_coordinates(&overlay, 0, 0).expect("in the overlay");
        vec2(x as f32, y as f32)
    };
    // Taken by its header, 20 points in
    let start = panel.at.get() + vec2(20.0, 10.0);
    widget.event(&pointer(&widget, gdk::EventType::ButtonPress, start - placed()));
    frame();
    let grab = panel.grab.get().expect("taken");
    assert!((grab - vec2(20.0, 10.0)).length() < 1.0, "{grab:?}");
    // Many small moves, each as GDK gives it: in the widget's points from where GTK has it now. GTK
    // places the widget again only every so often, so motion often comes before it has
    for k in 1..=40 {
        let to = start + vec2(3.0 * k as f32, 2.0 * k as f32);
        widget.event(&pointer(&widget, gdk::EventType::MotionNotify, to - placed()));
        // (Frames drawn while the pointer rests, as a tooltip waiting asks for)
        for _ in 0..3 {
            frame();
        }
        let at = panel.at.get();
        assert!((at - (to - grab)).length() < 1.0, "move {k}: the panel at {at:?}, the pointer at {to:?} taken {grab:?} in");
        if k % 3 == 0 {
            settle();
        }
    }
    let end = start + vec2(120.0, 80.0);
    widget.event(&pointer(&widget, gdk::EventType::ButtonRelease, end - placed()));
    frame();
    settle();
    frame();
    assert!((panel.at.get() - (end - grab)).length() < 1.0, "let go where it was: {:?}", panel.at.get());
    assert!(panel.grab.get().is_none(), "let go");
}
