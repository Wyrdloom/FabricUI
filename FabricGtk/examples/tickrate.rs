// TEMPORARY: measures the GDK frame clock's tick rate with nothing drawn.
fn main() {
    use fabric_gtk::gtk::{self, glib, prelude::*};
    gtk::init().unwrap();
    let w = gtk::Window::new(gtk::WindowType::Toplevel);
    w.set_default_size(800, 600);
    let a = gtk::DrawingArea::new();
    w.add(&a);
    w.show_all();
    let start = std::time::Instant::now();
    let times = std::rc::Rc::new(std::cell::RefCell::new(Vec::<f64>::new()));
    let t2 = times.clone();
    a.add_tick_callback(move |a, clock| {
        let el = start.elapsed().as_secs_f64();
        if el > 1.0 { t2.borrow_mut().push(el); }
        if el > 4.0 {
            let t = t2.borrow();
            let d: Vec<f64> = t.windows(2).map(|w| (w[1]-w[0])*1000.0).collect();
            let mean = d.iter().sum::<f64>() / d.len() as f64;
            let mon = a.display().monitor_at_window(&a.window().unwrap()).map(|m| m.refresh_rate());
            println!("ticks {} mean {:.2} ms min {:.2} max {:.2} monitor mHz {:?} clock refresh {:?}", d.len(), mean, d.iter().cloned().fold(f64::MAX, f64::min), d.iter().cloned().fold(0.0, f64::max), mon, clock.refresh_info(0));
            gtk::main_quit();
            return glib::ControlFlow::Break;
        }
        glib::ControlFlow::Continue
    });
    gtk::main();
}
