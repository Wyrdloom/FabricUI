//! TEMPORARY: measures how often an animating FabricArea's frames reach the screen, full screen on the fastest monitor.
//! PACING_ALL=1 also redraws the nav and header with every page frame, as Task Proxy's Redraw did.
fn main() {
    use fabric_gtk::gtk::{self, glib, prelude::*};
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::time::Instant;
    gtk::init().unwrap();
    let display = gtk::gdk::Display::default().unwrap();
    let (mut best, mut rate) = (0, 0);
    for n in 0..display.n_monitors() {
        let r = display.monitor(n).unwrap().refresh_rate();
        if r > rate {
            (best, rate) = (n, r);
        }
    }
    let all = std::env::var("PACING_ALL").is_ok();
    let start = Instant::now();
    let text_ui = |ui: &mut fabric_ui::Ui, t: f64| {
        for i in 0..60 {
            ui.label(&format!("Line {i}: the quick brown fox jumps over the lazy dog {}", if i == 0 { format!("{t:.3}") } else { String::new() }));
        }
    };
    let page = fabric_gtk::FabricArea::new(move |ui| {
        let t = start.elapsed().as_secs_f64();
        let r = ui.max_rect();
        let x = r.min.x + (t * 400.0) as f32 % r.width();
        ui.paint_rect(fabric_ui::Rect::from_min_size(fabric_ui::vec2(x, 0.0), fabric_ui::vec2(40.0, r.height())), fabric_ui::Color::rgb(0.8, 0.2, 0.2), 0.0);
        text_ui(ui, t);
        ui.ctx().request_repaint_after(0.0);
    }).unwrap();
    let nav = fabric_gtk::FabricArea::new(move |ui| text_ui(ui, 0.0)).unwrap();
    let header = fabric_gtk::FabricArea::new(move |ui| { ui.label("Header"); }).unwrap();
    nav.widget().set_size_request(260, -1);
    nav.widget().set_hexpand(false);
    header.widget().set_size_request(-1, 60);
    header.widget().set_vexpand(false);
    let rows = gtk::Box::new(gtk::Orientation::Vertical, 0);
    rows.pack_start(header.widget(), false, false, 0);
    rows.pack_start(page.widget(), true, true, 0);
    let cols = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    cols.pack_start(nav.widget(), false, false, 0);
    cols.pack_start(&rows, true, true, 0);
    let window = gtk::Window::new(gtk::WindowType::Toplevel);
    window.add(&cols);
    window.show_all();
    window.fullscreen_on_monitor(&gtk::prelude::GtkWindowExt::screen(&window).unwrap(), best);
    let frames: Rc<RefCell<Vec<(f64, f64)>>> = Rc::default();
    {
        let (frames, page2, nav, header) = (frames.clone(), page.clone(), nav.clone(), header.clone());
        page.on_output(move |_| {
            let t = start.elapsed().as_secs_f64();
            if t > 3.0 {
                frames.borrow_mut().push((t, page2.last_frame_ms()));
            }
            if all {
                nav.redraw();
                header.redraw();
            }
            if t > 8.0 {
                let f = frames.borrow();
                let mut d: Vec<f64> = f.windows(2).map(|w| (w[1].0 - w[0].0) * 1000.0).collect();
                d.sort_by(|a, b| a.partial_cmp(b).unwrap());
                let ms: f64 = f.iter().map(|x| x.1).sum::<f64>() / f.len() as f64;
                println!(
                    "gpu {} {}x{} @ {} mHz: {} frames in {:.2} s = {:.1} fps; interval p50 {:.2} p95 {:.2} max {:.2} ms; frame work {:.2} ms; nav {} header {}",
                    page2.presents_with_gpu(), page2.widget().allocated_width(), page2.widget().allocated_height(), rate,
                    f.len(), f.last().unwrap().0 - f[0].0, (f.len() - 1) as f64 / (f.last().unwrap().0 - f[0].0),
                    d[d.len() / 2], d[d.len() * 95 / 100], d[d.len() - 1], ms, nav.last_frame_ms(), header.last_frame_ms()
                );
                glib::idle_add_local_once(gtk::main_quit);
            }
        });
    }
    gtk::main();
}
