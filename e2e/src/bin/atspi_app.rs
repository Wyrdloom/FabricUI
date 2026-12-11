//! The demo in a window, bridged to screen readers, for the end-to-end test that reads it over
//! AT-SPI (`tests/atspi.rs`): `atspi-app winit` shows it in a winit window
//! (`AccessKitWinit`), `atspi-app gtk` in a GTK one (`FabricArea::enable_screen_readers`). The
//! test runs it with the session and accessibility buses of its own in its environment, and asks
//! for keys on its stdin, a line each: `tab`, `back` (Shift+Tab), or `quit`. Keys are given to the
//! UI as the window would give them, the GTK window's through GDK's events, so a test needs no
//! keyboard of the desktop's and no focus from it; the window is told it has focus, which a
//! screen reader follows focus in.

// (The demo's own window and features aren't used here: only its widgets, `demo_ui`)
#[path = "../../../examples/demo.rs"]
#[allow(dead_code, unused_imports, unexpected_cfgs)]
mod demo;

use std::io::BufRead;

/// A line of stdin.
enum Command {
    Tab,
    Back,
    Quit,
}

fn command(line: &str) -> Option<Command> {
    match line.trim() {
        "tab" => Some(Command::Tab),
        "back" => Some(Command::Back),
        "quit" => Some(Command::Quit),
        _ => None,
    }
}

/// Reads stdin's commands on a thread of their own, handing each to `send` (stdin closing is quit).
fn read_commands(send: impl Fn(Command) + Send + 'static) {
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if let Some(c) = command(&line) {
                send(c);
            }
        }
        send(Command::Quit);
    });
}

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("winit") => winit_app::run(),
        #[cfg(target_os = "linux")]
        Some("gtk") => gtk_app::run(),
        other => {
            eprintln!("atspi-app: run as `atspi-app winit` or `atspi-app gtk`, not {other:?}");
            std::process::exit(2);
        }
    }
}

mod winit_app {
    use super::{Command, demo, read_commands};
    use fabric_ui::winit_input::{AccessKitWinit, WinitInput};
    use fabric_ui::{Context, InputEvent, Key, Modifiers, Rect, UiRenderer, Vec2, vec2};
    use std::sync::Arc;
    use std::time::Instant;
    use winit::application::ApplicationHandler;
    use winit::event::WindowEvent;
    use winit::event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy};
    use winit::window::{Window, WindowId};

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
        access: Option<AccessKitWinit>,
        ctx: Context,
        input: WinitInput,
        start: Instant,
        demo: demo::Demo,
        /// Keys asked for on stdin, for the next frame.
        keys: Vec<Modifiers>,
        proxy: EventLoopProxy<Command>,
    }

    impl App {
        fn draw(&mut self) {
            let Some(gpu) = &mut self.gpu else { return };
            let ppp = gpu.window.scale_factor() as f32;
            self.ctx.set_pixels_per_point(ppp);
            self.input.pixels_per_point = ppp;
            let size = vec2(gpu.config.width as f32 / ppp, gpu.config.height as f32 / ppp);
            if let Some(a) = &self.access {
                a.add_requests(&mut self.input);
            }
            let mut input = self.input.take(self.start.elapsed().as_secs_f64());
            // A key asked for, as the window gives one: a frame of its own each
            if !self.keys.is_empty() {
                input.modifiers = self.keys.remove(0);
                input.events.push(InputEvent::Key(Key::Tab));
            }
            self.ctx.begin_frame(input);
            {
                let panel = Rect::from_min_size(vec2(0.0, 0.0), size);
                let mut ui = self.ctx.ui(panel, "panel");
                ui.paint_background(panel);
                let inner = Rect::from_min_max(panel.min + vec2(10.0, 10.0), panel.max - vec2(10.0, 10.0));
                let mut ui = ui.child_ui(inner, fabric_ui::Direction::Vertical);
                demo::demo_ui(&mut ui, &mut self.demo);
            }
            let out = self.ctx.end_frame();
            self.input.apply_output(&gpu.window, &out, self.ctx.focused());
            if let Some(a) = &mut self.access {
                a.update(&out, ppp, Vec2::ZERO);
            }
            if let wgpu::CurrentSurfaceTexture::Success(frame) | wgpu::CurrentSurfaceTexture::Suboptimal(frame) = gpu.surface.get_current_texture() {
                let view = frame.texture.create_view(&Default::default());
                gpu.renderer.prepare(&gpu.device, &gpu.queue, &mut self.ctx.fonts, &out, [gpu.config.width, gpu.config.height], ppp);
                let mut enc = gpu.device.create_command_encoder(&Default::default());
                {
                    let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("atspi-app"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &view,
                            resolve_target: None,
                            ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
                            depth_slice: None,
                        })],
                        ..Default::default()
                    });
                    gpu.renderer.paint(&mut pass, [gpu.config.width, gpu.config.height]);
                }
                gpu.queue.submit([enc.finish()]);
                gpu.queue.present(frame);
            } else {
                gpu.surface.configure(&gpu.device, &gpu.config);
            }
            if out.needs_repaint || self.input.has_events() || !self.keys.is_empty() {
                gpu.window.request_redraw();
            }
        }
    }

    impl ApplicationHandler<Command> for App {
        fn resumed(&mut self, el: &ActiveEventLoop) {
            if self.gpu.is_some() {
                return;
            }
            let window = Arc::new(el.create_window(Window::default_attributes().with_title("FabricUI demo").with_visible(false).with_active(false)).unwrap());
            let w = window.clone();
            let mut access = AccessKitWinit::new(el, &window, move || w.request_redraw());
            // (Focused, whatever the desktop's focus: a screen reader follows focus in the window that has it)
            access.on_window_event(&window, &WindowEvent::Focused(true));
            self.access = Some(access);
            window.set_visible(true);
            let instance = wgpu::Instance::default();
            let surface = instance.create_surface(window.clone()).unwrap();
            let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())).expect("a GPU");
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
            window.request_redraw();
            self.gpu = Some(Gpu { window, surface, device, queue, config, renderer });
            let proxy = self.proxy.clone();
            read_commands(move |c| {
                let _ = proxy.send_event(c);
            });
        }

        fn user_event(&mut self, el: &ActiveEventLoop, c: Command) {
            match c {
                Command::Tab => self.keys.push(Modifiers::default()),
                Command::Back => self.keys.push(Modifiers::SHIFT),
                Command::Quit => return el.exit(),
            }
            if let Some(gpu) = &self.gpu {
                gpu.window.request_redraw();
            }
        }

        fn window_event(&mut self, el: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
            let Some(gpu) = &mut self.gpu else { return };
            if let Some(a) = &mut self.access {
                // (The desktop's focus isn't the test's: the window keeps it)
                if !matches!(event, WindowEvent::Focused(false)) {
                    a.on_window_event(&gpu.window, &event);
                }
            }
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

    pub fn run() {
        let el = EventLoop::<Command>::with_user_event().build().unwrap();
        let proxy = el.create_proxy();
        let mut app = App { gpu: None, access: None, ctx: Context::new(), input: WinitInput::new(1.0), start: Instant::now(), demo: demo::Demo::start(), keys: Vec::new(), proxy };
        el.run_app(&mut app).unwrap();
    }
}

#[cfg(target_os = "linux")]
mod gtk_app {
    use super::{Command, demo, read_commands};
    use fabric_gtk::FabricArea;
    use fabric_gtk::gtk::{self, gdk, glib, prelude::*};
    use gtk::glib::translate::{ToGlibPtr, ToGlibPtrMut};
    use std::cell::RefCell;

    thread_local! {
        /// The window's area, for the commands handed to GTK's thread.
        static AREA: RefCell<Option<FabricArea>> = const { RefCell::new(None) };
    }

    /// A key event of `kind` for `keyval` with modifier `state`, on `window`, as GDK makes one.
    fn key_event(window: &gdk::Window, kind: gdk::EventType, keyval: u32, state: u32) -> gdk::Event {
        let mut ev = gdk::Event::new(kind);
        // SAFETY: a key event GDK made, its fields set as GDK's own are; the window is referenced for the event,
        // which frees it with the event, and the device is the seat's keyboard
        unsafe {
            let raw: *mut gdk::ffi::GdkEventKey = ToGlibPtrMut::<*mut gdk::ffi::GdkEvent>::to_glib_none_mut(&mut ev).0 as *mut _;
            (*raw).window = window.to_glib_full();
            (*raw).send_event = 1;
            (*raw).time = gtk::current_event_time();
            (*raw).state = state;
            (*raw).keyval = keyval;
            (*raw).hardware_keycode = 23;
        }
        if let Some(keyboard) = window.display().default_seat().and_then(|s| s.keyboard()) {
            ev.set_device(Some(&keyboard));
        }
        ev
    }

    /// GTK's focus moving into `window`, as the desktop moves it.
    fn focus_in(window: &gdk::Window) {
        let mut ev = gdk::Event::new(gdk::EventType::FocusChange);
        // SAFETY: as `key_event`'s
        unsafe {
            let raw: *mut gdk::ffi::GdkEventFocus = ToGlibPtrMut::<*mut gdk::ffi::GdkEvent>::to_glib_none_mut(&mut ev).0 as *mut _;
            (*raw).window = window.to_glib_full();
            (*raw).send_event = 1;
            (*raw).in_ = 1;
        }
        gtk::main_do_event(&mut ev);
    }

    fn press(c: Command) {
        let (keyval, state) = match c {
            Command::Tab => (*gdk::keys::constants::Tab, 0),
            Command::Back => (*gdk::keys::constants::ISO_Left_Tab, gdk::ModifierType::SHIFT_MASK.bits()),
            Command::Quit => return gtk::main_quit(),
        };
        AREA.with(|a| {
            let Some(area) = a.borrow().clone() else { return };
            let Some(window) = area.widget().window() else { return };
            // (Focus given again first, as the desktop gives it: a click in another window while the check ran took
            // it away, and the demo, no longer focused, let go of Shift and left the keys to GTK, 2026-12-11)
            focus_in(&window);
            for kind in [gdk::EventType::KeyPress, gdk::EventType::KeyRelease] {
                area.widget().event(&key_event(&window, kind, keyval, state));
            }
        });
    }

    pub fn run() {
        gtk::init().expect("GTK starts (a display)");
        let mut d = demo::Demo::start();
        let area = FabricArea::new(move |ui| {
            let r = ui.max_rect();
            ui.paint_background(r);
            let inner = fabric_ui::Rect::from_min_max(r.min + fabric_ui::vec2(10.0, 10.0), r.max - fabric_ui::vec2(10.0, 10.0));
            let mut ui = ui.child_ui(inner, fabric_ui::Direction::Vertical);
            demo::demo_ui(&mut ui, &mut d);
        })
        .expect("a GPU");
        area.enable_screen_readers();
        let window = gtk::Window::new(gtk::WindowType::Toplevel);
        window.set_title("FabricUI demo");
        window.set_default_size(800, 600);
        window.add(area.widget());
        window.connect_destroy(|_| gtk::main_quit());
        // (Shown without taking the desktop's focus from whatever is being used: the check gives the demo its focus
        // itself, before each key)
        window.set_focus_on_map(false);
        window.show_all();
        area.widget().grab_focus();
        if let Some(w) = window.window() {
            focus_in(&w);
        }
        AREA.with(|a| *a.borrow_mut() = Some(area));
        let context = glib::MainContext::default();
        read_commands(move |c| context.invoke(move || press(c)));
        gtk::main();
    }
}
