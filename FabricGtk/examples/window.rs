//! Fabric UI's widgets in a GTK window. Run with `cargo run -p fabric_gtk --example window`.

#[cfg(target_os = "linux")]
fn main() {
    use fabric_gtk::gtk;
    use fabric_gtk::gtk::prelude::*;

    gtk::init().expect("GTK couldn't start (no display?)");
    let mut demo = Demo::default();
    let area = fabric_gtk::FabricArea::new(move |ui| demo.ui(ui)).expect("a GPU to draw with");
    // The bundled font has no Chinese or Japanese: the system's fonts fill them in (the
    // `system-fonts` feature, turned on for the examples), so composed text shows
    area.context().fonts.set_system_fonts(true);
    let window = gtk::Window::new(gtk::WindowType::Toplevel);
    window.set_title("Fabric UI in GTK");
    window.set_default_size(420, 720);
    window.add(area.widget());
    window.connect_delete_event(|_, _| {
        gtk::main_quit();
        gtk::glib::Propagation::Proceed
    });
    window.show_all();
    area.widget().grab_focus();
    gtk::main();
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("GTK windows are for Linux: elsewhere, use the winit adapter (fabric_ui's demo example).");
}

#[derive(Default)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
struct Demo {
    clicks: u32,
    enabled: bool,
    shadows: bool,
    mode: usize,
    tab: usize,
    strength: f32,
    name: String,
    notes: String,
    quality: usize,
    color: [f32; 4],
    selected_node: usize,
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
impl Demo {
    fn ui(&mut self, ui: &mut fabric_ui::Ui) {
        let screen = ui.max_rect();
        let inner = fabric_ui::Rect::from_min_max(screen.min + fabric_ui::vec2(10.0, 10.0), screen.max - fabric_ui::vec2(10.0, 10.0));
        let mut ui = ui.child_ui(inner, fabric_ui::Direction::Vertical);
        ui.scroll_area("main", f32::INFINITY, |ui| {
            ui.heading("Fabric UI in GTK");
            ui.tabs(&mut self.tab, &["Widgets", "Tree", "About"]);
            ui.separator();
            match self.tab {
                0 => self.widgets(ui),
                1 => self.tree(ui),
                _ => {
                    ui.wrapped_label("Drawn with wgpu in a GTK drawing area: presented straight from the GPU on Wayland, and read back into an image that cairo paints elsewhere. Keys, the mouse, scrolling and input methods come through GTK.");
                }
            }
        });
    }

    fn widgets(&mut self, ui: &mut fabric_ui::Ui) {
        ui.panel("Buttons", |ui| {
            ui.horizontal(|ui| {
                if ui.button("Click me").clicked() {
                    self.clicks += 1;
                }
                ui.small_button("small");
            });
            ui.label(&format!("Clicked {} times", self.clicks));
            ui.checkbox(&mut self.enabled, "Enabled");
            ui.toggle(&mut self.shadows, "Shadows");
            ui.segmented(&mut self.mode, &["Size", "Move", "Rotate"]);
        });
        ui.panel("Values", |ui| {
            ui.slider(&mut self.strength, 0.0..=10.0, "Strength");
            ui.combo("Quality", &mut self.quality, &["Low", "Medium", "High"]);
            ui.color_edit(&mut self.color, "Colour");
        });
        ui.panel("Text", |ui| {
            ui.text_edit(&mut self.name, "Name (input methods work: 日本語)");
            ui.text_edit_multiline(&mut self.notes, "Notes…", 3);
        });
    }

    fn tree(&mut self, ui: &mut fabric_ui::Ui) {
        let sel = &mut self.selected_node;
        for (i, name) in ["root", "trunk", "branch"].iter().enumerate() {
            if ui
                .tree_node(i, name, *sel == i, true, i == 0, |ui| {
                    for j in 0..3 {
                        let k = 10 + i * 10 + j;
                        if ui.tree_node(k, &format!("leaf {j}"), *sel == k, false, false, |_| {}).clicked() {
                            *sel = k;
                        }
                    }
                })
                .clicked()
            {
                *sel = i;
            }
        }
    }
}
