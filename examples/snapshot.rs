//! Renders a sample UI without a window and saves it as a PPM image (for checking the look).
//! `cargo run -p fabric_ui --example snapshot -- out.ppm [scale]`, or in one of Task Proxy's
//! themes: `cargo run -p fabric_ui --features themes,system-fonts --example snapshot -- out.ppm 1 Nocturne`

use fabric_ui::{ButtonState, Color, Context, ImageFormat, OffscreenRenderer, Rect, UiInput, vec2};

fn sample(ui: &mut fabric_ui::Ui, s: &mut (bool, bool, usize, f32, f32, String, usize, [f32; 4], usize)) {
    ui.heading("FabricUI");
    let mut tab = 0;
    ui.tabs(&mut tab, &["Widgets", "Tree", "About"]);
    ui.separator();
    ui.panel("Buttons", |ui| {
        ui.horizontal(|ui| {
            ui.button("Click me");
            ui.small_button("small");
            let danger = ui.theme().danger;
            ui.button_with("Delete", &danger, None);
        });
        ui.checkbox(&mut s.0, "Enabled");
        ui.toggle(&mut s.1, "Shadows");
        ui.horizontal(|ui| {
            ui.radio_value(&mut s.2, 0, "Size");
            ui.radio_value(&mut s.2, 1, "Move");
        });
        ui.segmented(&mut s.2, &["Size", "Move", "Rotate"]);
    });
    ui.panel("Values", |ui| {
        ui.slider(&mut s.3, 0.0..=10.0, "Strength");
        ui.drag_value(&mut s.4, 0.01, None, "Speed");
        ui.combo("Quality", &mut s.6, &["Low", "Medium", "High"]);
        ui.color_edit(&mut s.7, "Colour");
        ui.text_edit(&mut s.5, "Name");
    });
    ui.collapsing("Tree", true, |ui| {
        for (i, n) in ["root", "trunk", "branch"].iter().enumerate() {
            let sel = s.8;
            if ui.tree_node(i, n, sel == i, i < 2, true, |ui| {
                ui.tree_node(100 + i, "leaf", false, false, false, |_| {});
            }).clicked() {
                s.8 = i;
            }
        }
    });
    ui.wrapped_label("Proportional text from a real font, wrapped to the panel's width. Ünïcödé, سلام عليكم, 漢字かな and 😀 too.");
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let path = args.get(1).cloned().unwrap_or_else(|| "fabric_ui.ppm".into());
    let ppp: f32 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(1.0);
    let (w_pt, h_pt) = (380.0, 760.0);
    let (w, h) = ((w_pt * ppp) as u32, (h_pt * ppp) as u32);

    let mut image = OffscreenRenderer::headless([w, h], ImageFormat::Rgba8).expect("a GPU to draw with");
    let mut ctx = Context::new();
    ctx.set_pixels_per_point(ppp);
    #[cfg(feature = "themes")]
    if let Some(name) = args.get(3) {
        ctx.theme = fabric_ui::Theme::named(name).unwrap_or_else(|| panic!("no theme named {name}"));
    }
    let mut state = (true, false, 1usize, 4.0f32, 1.25f32, String::from("Tree"), 1usize, [0.3, 0.6, 0.9, 1.0], 1usize);
    let rect = Rect::from_min_size(vec2(0.0, 0.0), vec2(w_pt, h_pt));
    // Hover the first button on the last frame, so the hover look shows too
    let mut out = None;
    for frame in 0..3 {
        let input = UiInput { pointer: Some(vec2(40.0, 108.0)), primary: ButtonState::default(), time: frame as f64, ..Default::default() };
        out = Some(ctx.run(input, rect, |ui| {
            ui.paint_background(rect);
            let inner = Rect::from_min_max(rect.min + vec2(10.0, 10.0), rect.max - vec2(10.0, 10.0));
            let mut ui = ui.child_ui(inner, fabric_ui::Direction::Vertical);
            sample(&mut ui, &mut state);
        }));
    }
    let out = out.unwrap();
    let rgba = image.render(&mut ctx.fonts, &out, ppp, Color::BLACK).expect("the frame drawn");
    let mut ppm = format!("P6\n{w} {h}\n255\n").into_bytes();
    for p in rgba.as_chunks::<4>().0 {
        ppm.extend_from_slice(&p[..3]);
    }
    std::fs::write(&path, ppm).unwrap();
    println!("wrote {path} ({w}x{h}, {} quads, {} draw calls)", out.quads.len(), out.cmds.len());
}
