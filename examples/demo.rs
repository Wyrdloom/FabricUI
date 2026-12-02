//! FabricUI demo: every widget in a window. Run with `cargo run -p fabric_ui --example demo`.

use fabric_ui::winit_input::WinitInput;
use fabric_ui::{Color, Context, Rect, UiRenderer, Vec2, vec2};
use std::sync::Arc;
use std::time::Instant;
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::window::{Window, WindowId};

#[derive(Default)]
struct Demo {
    clicks: u32,
    enabled: bool,
    shadows: bool,
    mode: usize,
    tab: usize,
    strength: f32,
    speed: f32,
    name: String,
    notes: String,
    quality: usize,
    color: [f32; 4],
    selected_node: usize,
}

struct Gpu {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    renderer: UiRenderer,
}

struct App {
    gpu: Option<Gpu>,
    ctx: Context,
    input: WinitInput,
    start: Instant,
    demo: Demo,
}

impl App {
    fn draw(&mut self) {
        let Some(gpu) = &mut self.gpu else { return };
        let ppp = gpu.window.scale_factor() as f32;
        self.ctx.set_pixels_per_point(ppp);
        self.input.pixels_per_point = ppp;
        let size = vec2(gpu.config.width as f32 / ppp, gpu.config.height as f32 / ppp);
        let input = self.input.take(self.start.elapsed().as_secs_f64());
        let d = &mut self.demo;
        self.ctx.begin_frame(input);
        {
            let panel = Rect::from_min_size(vec2(0.0, 0.0), vec2(380.0, size.y));
            let bg = self.ctx.theme.panel_bg;
            let mut ui = self.ctx.ui(panel, "panel");
            ui.paint_rect(panel, bg, 0.0);
            let inner = Rect::from_min_max(panel.min + vec2(10.0, 10.0), panel.max - vec2(10.0, 10.0));
            let mut ui = ui.child_ui(inner, fabric_ui::Direction::Vertical);
            ui.scroll_area("main", f32::INFINITY, |ui| {
                ui.heading("FabricUI demo");
                ui.tabs(&mut d.tab, &["Widgets", "Tree", "About"]);
                ui.separator();
                match d.tab {
                    0 => {
                        ui.panel("Buttons", |ui| {
                            ui.horizontal(|ui| {
                                if ui.button("Click me").clicked() {
                                    d.clicks += 1;
                                }
                                ui.small_button("small");
                                let danger = ui.theme().danger;
                                ui.button_with("Delete", &danger, None);
                            });
                            ui.label(&format!("Clicked {} times", d.clicks));
                            let r = ui.button_with("Full width", &ui.theme().button.clone(), Some(f32::INFINITY));
                            ui.tooltip(&r, "Buttons can fill the row. Tooltips wrap long text onto several lines.");
                            ui.checkbox(&mut d.enabled, "Enabled");
                            ui.toggle(&mut d.shadows, "Shadows");
                            ui.horizontal(|ui| {
                                ui.radio_value(&mut d.mode, 0, "Size");
                                ui.radio_value(&mut d.mode, 1, "Move");
                                ui.radio_value(&mut d.mode, 2, "Rotate");
                            });
                            ui.segmented(&mut d.mode, &["Size", "Move", "Rotate"]);
                        });
                        ui.panel("Values", |ui| {
                            ui.slider(&mut d.strength, 0.0..=10.0, "Strength");
                            ui.drag_value(&mut d.speed, 0.01, None, "Speed");
                            ui.combo("Quality", &mut d.quality, &["Low", "Medium", "High", "Ultra"]);
                            ui.color_edit(&mut d.color, "Colour");
                            ui.add_enabled(d.enabled, |ui| {
                                ui.slider(&mut d.strength, 0.0..=10.0, "Needs Enabled");
                            });
                        });
                        ui.panel("Text", |ui| {
                            ui.text_edit(&mut d.name, "Name (Unicode works: héllo, 日本)");
                            ui.text_edit_multiline(&mut d.notes, "Notes…", 3);
                            ui.wrapped_label("Wrapped text flows onto as many lines as it needs to fit the width of the panel it's in.");
                            ui.small("Small, dim text for hints.");
                        });
                    }
                    1 => {
                        ui.group(|ui| {
                            let sel = &mut d.selected_node;
                            for (i, name) in ["root", "trunk", "branch"].iter().enumerate() {
                                if ui.tree_node(i, name, *sel == i, true, i == 0, |ui| {
                                    for j in 0..3 {
                                        let k = 10 + i * 10 + j;
                                        if ui.tree_node(k, &format!("leaf {j}"), *sel == k, false, false, |_| {}).clicked() {
                                            *sel = k;
                                        }
                                    }
                                }).clicked() {
                                    *sel = i;
                                }
                            }
                        });
                    }
                    _ => {
                        ui.collapsing("What is this?", true, |ui| {
                            ui.wrapped_label("An immediate-mode widget library for desktop tools, drawn with wgpu.");
                        });
                        ui.columns(2, |i, ui| {
                            ui.label(if i == 0 { "Left column" } else { "Right column" });
                            ui.button("A button");
                        });
                    }
                }
            });
        }
        let out = self.ctx.end_frame();
        let frame = match gpu.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(f) | wgpu::CurrentSurfaceTexture::Suboptimal(f) => f,
            _ => {
                gpu.surface.configure(&gpu.device, &gpu.config);
                return;
            }
        };
        let view = frame.texture.create_view(&Default::default());
        gpu.renderer.prepare(&gpu.device, &gpu.queue, &mut self.ctx.fonts, &out, [gpu.config.width, gpu.config.height], ppp);
        let mut enc = gpu.device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("demo"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color { r: 0.02, g: 0.02, b: 0.03, a: 1.0 }), store: wgpu::StoreOp::Store },
                    depth_slice: None,
                })],
                ..Default::default()
            });
            gpu.renderer.paint(&mut pass, [gpu.config.width, gpu.config.height]);
        }
        gpu.queue.submit([enc.finish()]);
        frame.present();
        if out.needs_repaint {
            gpu.window.request_redraw();
        }
        let _ = Color::WHITE;
        let _: Vec2 = Vec2::ZERO;
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.gpu.is_some() {
            return;
        }
        let window = Arc::new(el.create_window(Window::default_attributes().with_title("FabricUI demo")).unwrap());
        let instance = wgpu::Instance::default();
        let surface = instance.create_surface(window.clone()).unwrap();
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())).unwrap();
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).unwrap();
        let size = window.inner_size();
        let caps = surface.get_capabilities(&adapter);
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: caps.formats[0],
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::AutoVsync,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &config);
        let renderer = UiRenderer::new(&device, config.format);
        self.input.pixels_per_point = window.scale_factor() as f32;
        self.gpu = Some(Gpu { window, surface, device, queue, config, renderer });
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(gpu) = &mut self.gpu else { return };
        match &event {
            WindowEvent::CloseRequested => el.exit(),
            WindowEvent::Resized(s) => {
                gpu.config.width = s.width.max(1);
                gpu.config.height = s.height.max(1);
                gpu.surface.configure(&gpu.device, &gpu.config);
                gpu.window.request_redraw();
            }
            WindowEvent::RedrawRequested => self.draw(),
            _ => {
                if self.input.on_event(&event) {
                    gpu.window.request_redraw();
                }
            }
        }
    }
}

fn main() {
    let el = EventLoop::new().unwrap();
    let mut app = App { gpu: None, ctx: Context::new(), input: WinitInput::new(1.0), start: Instant::now(), demo: Demo { strength: 4.0, speed: 1.25, color: [0.3, 0.6, 0.9, 1.0], enabled: true, ..Default::default() } };
    el.run_app(&mut app).unwrap();
}
