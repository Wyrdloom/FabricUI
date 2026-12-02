//! Renders a sample UI without a window and saves it as a PPM image (for checking the look).
//! `cargo run -p fabric_ui --example snapshot -- out.ppm [scale]`

use fabric_ui::{ButtonState, Context, Rect, UiInput, UiRenderer, vec2};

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

    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())).unwrap();
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).unwrap();
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = target.create_view(&Default::default());
    let mut renderer = UiRenderer::new(&device, format);
    let mut ctx = Context::new();
    ctx.set_pixels_per_point(ppp);
    let mut state = (true, false, 1usize, 4.0f32, 1.25f32, String::from("Tree"), 1usize, [0.3, 0.6, 0.9, 1.0], 1usize);
    let rect = Rect::from_min_size(vec2(0.0, 0.0), vec2(w_pt, h_pt));
    // Hover the first button on the last frame, so the hover look shows too
    let mut out = None;
    for frame in 0..3 {
        let input = UiInput { pointer: Some(vec2(40.0, 108.0)), primary: ButtonState::default(), time: frame as f64, ..Default::default() };
        out = Some(ctx.run(input, rect, |ui| {
            let bg = ui.theme().panel_bg;
            ui.paint_rect(rect, bg, 0.0);
            let inner = Rect::from_min_max(rect.min + vec2(10.0, 10.0), rect.max - vec2(10.0, 10.0));
            let mut ui = ui.child_ui(inner, fabric_ui::Direction::Vertical);
            sample(&mut ui, &mut state);
        }));
    }
    let out = out.unwrap();
    renderer.prepare(&device, &queue, &mut ctx.fonts, &out, [w, h], ppp);
    let bytes_per_row = (w * 4).next_multiple_of(256);
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: (bytes_per_row * h) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut enc = device.create_command_encoder(&Default::default());
    {
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
                depth_slice: None,
            })],
            ..Default::default()
        });
        renderer.paint(&mut pass, [w, h]);
    }
    enc.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo { texture: &target, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
        wgpu::TexelCopyBufferInfo { buffer: &readback, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(bytes_per_row), rows_per_image: Some(h) } },
        wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
    );
    queue.submit([enc.finish()]);
    readback.slice(..).map_async(wgpu::MapMode::Read, |_| {});
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let data = readback.slice(..).get_mapped_range();
    let mut ppm = format!("P6\n{w} {h}\n255\n").into_bytes();
    for y in 0..h {
        for x in 0..w {
            let i = (y * bytes_per_row + x * 4) as usize;
            ppm.extend_from_slice(&data[i..i + 3]);
        }
    }
    std::fs::write(&path, ppm).unwrap();
    println!("wrote {path} ({w}x{h}, {} quads, {} draw calls)", out.quads.len(), out.cmds.len());
}
