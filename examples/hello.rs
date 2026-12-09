//! The smallest complete Fabric UI app: a winit window, a wgpu surface, and a panel with a
//! counter and a slider. Run with `cargo run --example hello`.
//!
//! It's the Getting Started page's example on wyrdloom.com (examples/docs.rs captures it).

use fabric_ui::winit_input::WinitInput;
use fabric_ui::{Context, Direction, Rect, Ui, UiRenderer, vec2};
use std::sync::Arc;
use std::time::Instant;
use winit::application::ApplicationHandler;
use winit::event::{StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Window, WindowId};

/// What the UI shows and edits. Fabric UI keeps none of it: the app owns its state.
pub struct Hello {
    pub clicks: u32,
    pub volume: f32,
}

/// The UI, described again every frame.
pub fn hello_ui(ui: &mut Ui, app: &mut Hello) {
    ui.heading("Hello, Fabric UI");
    ui.label(&format!("Clicked {} times", app.clicks));
    if ui.button("Click me").clicked() {
        app.clicks += 1;
    }
    ui.slider(&mut app.volume, 0.0..=1.0, "Volume");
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
    hello: Hello,
    /// What the event loop waits for after the last frame.
    flow: ControlFlow,
}

impl App {
    fn draw(&mut self) {
        let Some(gpu) = &mut self.gpu else { return };
        // Sizes are in points; the window's scale factor turns them into pixels
        let ppp = gpu.window.scale_factor() as f32;
        self.ctx.set_pixels_per_point(ppp);
        self.input.pixels_per_point = ppp;
        let size = vec2(gpu.config.width as f32 / ppp, gpu.config.height as f32 / ppp);

        // One frame: the input since the last one in, what to draw out
        let input = self.input.take(self.start.elapsed().as_secs_f64());
        let screen = Rect::from_min_size(vec2(0.0, 0.0), size);
        let hello = &mut self.hello;
        let out = self.ctx.run(input, screen, |ui| {
            let bg = ui.theme().panel_bg;
            ui.paint_rect(screen, bg, 0.0);
            let mut ui = ui.child_ui(screen.expand(-12.0), Direction::Vertical);
            hello_ui(&mut ui, hello);
        });

        let frame = match gpu.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(f) | wgpu::CurrentSurfaceTexture::Suboptimal(f) => f,
            _ => {
                gpu.surface.configure(&gpu.device, &gpu.config);
                return;
            }
        };
        let view = frame.texture.create_view(&Default::default());
        let target = [gpu.config.width, gpu.config.height];
        gpu.renderer.prepare(&gpu.device, &gpu.queue, &mut self.ctx.fonts, &out, target, ppp);
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ui"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
                    depth_slice: None,
                })],
                ..Default::default()
            });
            gpu.renderer.paint(&mut pass, target);
        }
        gpu.queue.submit([encoder.finish()]);
        gpu.queue.present(frame);
        // A caret blinking or a tooltip waiting, or input waiting for a frame of its own (a key
        // after Tab, or pressed with other modifiers): draw again soon
        if out.needs_repaint || self.input.has_events() {
            gpu.window.request_redraw();
        }
        // Text left out for want of room in the glyph atlas: drawn again in a while
        self.flow = fabric_ui::winit_input::control_flow(&out, Instant::now());
    }
}

impl ApplicationHandler for App {
    fn new_events(&mut self, _: &ActiveEventLoop, cause: StartCause) {
        if let (StartCause::ResumeTimeReached { .. }, Some(gpu)) = (cause, &self.gpu) {
            self.flow = ControlFlow::Wait;
            gpu.window.request_redraw();
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        event_loop.set_control_flow(self.flow);
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gpu.is_some() {
            return;
        }
        let attributes = Window::default_attributes().with_title("Hello, Fabric UI").with_inner_size(winit::dpi::LogicalSize::new(360.0, 160.0));
        let window = Arc::new(event_loop.create_window(attributes).unwrap());
        let instance = wgpu::Instance::default();
        let surface = instance.create_surface(window.clone()).unwrap();
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())).unwrap();
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).unwrap();
        let size = window.inner_size();
        let caps = surface.get_capabilities(&adapter);
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: caps.formats[0],
            color_space: wgpu::SurfaceColorSpace::Auto,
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

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(gpu) = &mut self.gpu else { return };
        match &event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                gpu.config.width = size.width.max(1);
                gpu.config.height = size.height.max(1);
                gpu.surface.configure(&gpu.device, &gpu.config);
                gpu.window.request_redraw();
            }
            WindowEvent::RedrawRequested => self.draw(),
            // Everything else is input: the UI redraws when it may have changed
            _ => {
                if self.input.on_event(&event) {
                    gpu.window.request_redraw();
                }
            }
        }
    }
}

fn main() {
    let event_loop = EventLoop::new().unwrap();
    let mut app = App { gpu: None, ctx: Context::new(), input: WinitInput::new(1.0), start: Instant::now(), hello: Hello { clicks: 0, volume: 0.5 }, flow: ControlFlow::Wait };
    event_loop.run_app(&mut app).unwrap();
}
