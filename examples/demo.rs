//! FabricUI demo: every widget in a window. Run with `cargo run -p fabric_ui --example demo`
//! (add `--features accesskit-winit` for screen readers: Narrator, VoiceOver, Orca).

use fabric_ui::winit_input::WinitInput;
use fabric_ui::widgets::{Column, ListOptions, Selection, SplitOptions, TabBarOptions, TableSort};
use fabric_ui::{Color, Context, Rect, RichText, SortDirection, Ui, UiRenderer, Vec2, vec2};
use std::sync::Arc;
use std::time::Instant;
use winit::application::ApplicationHandler;
use winit::event::{StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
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
    /// The last link opened in the rich text section.
    opened_link: String,
    lists: ListsDemo,
    look: LookDemo,
    text_tools: TextTools,
    menus: MenusDemo,
}

/// The lists tab's state: a big list, a sorted table, a tree and closable tabs.
struct ListsDemo {
    files: Selection,
    rows: Vec<(String, u64)>,
    sort: Option<TableSort>,
    table: Selection,
    tree: String,
    tabs: Vec<String>,
    tab: usize,
}

impl Default for ListsDemo {
    fn default() -> Self {
        ListsDemo {
            files: Selection::new(),
            rows: (0..20_000).map(|i| (format!("src/file{i:05}.rs"), ((i * 7919) % 100_000) as u64)).collect(),
            sort: None,
            table: Selection::new(),
            tree: String::new(),
            tabs: ["main.rs", "lib.rs", "list.rs", "table.rs", "tree.rs", "split.rs", "tab_bar.rs"].map(String::from).to_vec(),
            tab: 0,
        }
    }
}

/// The theme and accessibility choices the demo's Themes panel makes, and those last applied.
#[derive(Default)]
struct LookDemo {
    theme: usize,
    a11y: fabric_ui::Accessibility,
    applied: Option<(usize, fabric_ui::Accessibility)>,
}

/// Task Proxy's themes (run with `--features themes,system-fonts` to have them) and the
/// accessibility choices, applied to the whole demo.
fn themes(ui: &mut fabric_ui::Ui, s: &mut LookDemo) {
    ui.panel("Themes and accessibility", |ui| {
        #[cfg(feature = "themes")]
        {
            let names: Vec<&str> = fabric_ui::themes::ALL.iter().map(|t| t.name).collect();
            ui.combo("Theme", &mut s.theme, &names);
        }
        #[cfg(not(feature = "themes"))]
        ui.small("Run with --features themes,system-fonts for Task Proxy's 48 themes.");
        let mut percent = s.a11y.text_scale * 100.0;
        ui.slider(&mut percent, 80.0..=160.0, "Text size %");
        s.a11y.text_scale = (percent / 5.0).round() * 5.0 / 100.0;
        ui.checkbox(&mut s.a11y.reduce_motion, "Reduce motion");
        ui.checkbox(&mut s.a11y.underline_links, "Underline links");
        ui.checkbox(&mut s.a11y.strong_focus, "Stronger focus outline");
        ui.checkbox(&mut s.a11y.tooltips, "Show tooltips");
    });
    let chosen = (s.theme, s.a11y);
    if s.applied != Some(chosen) {
        #[cfg(feature = "themes")]
        let base = fabric_ui::themes::ALL[s.theme].theme();
        #[cfg(not(feature = "themes"))]
        let base = fabric_ui::Theme::dark();
        ui.ctx().theme = base.with_accessibility(&s.a11y);
        s.applied = Some(chosen);
    }
}

/// The terminal and code editor shown in the demo.
struct TextTools {
    grid: fabric_ui::widgets::TerminalGrid,
    term: fabric_ui::widgets::TerminalViewState,
    editor: fabric_ui::widgets::CodeEditor,
}

impl Default for TextTools {
    fn default() -> Self {
        use fabric_ui::widgets::{CellFlags, TermColor, TerminalGrid};
        let mut grid = TerminalGrid::new(48, 6);
        grid.write(0, 0, "$ cargo test");
        grid.write(0, 1, "   Compiling fabric_ui");
        grid.write(0, 2, "test result: ok. 52 passed");
        grid.write(0, 3, "漢字 and emoji 🙂 take two cells");
        grid.write(0, 4, "$ ");
        for c in 0..12 {
            grid.cells[2 * 48 + c].fg = TermColor::Rgb(120, 220, 120);
            grid.cells[2 * 48 + c].flags = CellFlags::BOLD;
        }
        grid.cursor.row = 4;
        grid.cursor.col = 2;
        grid.cursor.blinking = true;
        let mut editor = fabric_ui::widgets::CodeEditor::new("fn main() {\n    let greeting = \"hello\";\n    println!(\"{greeting}\");\n}\n");
        editor.label = "main.rs".into();
        Self { grid, term: Default::default(), editor }
    }
}

/// A terminal's grid and a code editor, each in a box of its own.
fn text_tools(ui: &mut fabric_ui::Ui, t: &mut TextTools) {
    use fabric_ui::widgets::code_class;
    ui.panel("Terminal", |ui| {
        let rect = ui.allocate(vec2(f32::INFINITY, 120.0));
        let id = ui.make_id("demo terminal");
        let r = ui.terminal_at(rect, id, &t.grid, &mut t.term);
        // A real app sends `r.input` to its pty; here typed text is echoed onto the prompt line
        for i in r.input {
            if let fabric_ui::widgets::TerminalInput::Text(s) = i {
                let col = t.grid.cursor.col;
                // (Cells, not characters: a wide one takes two, a mark none)
                t.grid.cursor.col = t.grid.write(col, 4, &s).min(t.grid.cols - 1);
            }
        }
    });
    ui.panel("Code editor", |ui| {
        let rect = ui.allocate(vec2(f32::INFINITY, 160.0));
        let id = ui.make_id("demo editor");
        let r = ui.code_editor_at(rect, id, &mut t.editor);
        // A stand-in highlighter: keywords and strings, for the lines asked for
        if let Some(lines) = r.wants_tokens {
            for l in lines {
                let text = t.editor.line(l).unwrap_or("").to_string();
                let mut tokens = Vec::new();
                for word in text.split_inclusive(' ') {
                    let class = if ["fn ", "let "].contains(&word.trim_start()) { code_class("keyword") } else if word.contains('"') { code_class("string") } else { 0 };
                    tokens.push((word.encode_utf16().count() as u32, class));
                }
                t.editor.set_tokens(l, tokens);
            }
        }
    });
}

/// What the menus, dialogs, toasts, drag and drop, badges and icons section keeps.
#[derive(Default)]
struct MenusDemo {
    wrap: bool,
    confirm: bool,
    dialog: bool,
    title: String,
    left: Vec<String>,
    right: Vec<String>,
    unread: u32,
    icon: Option<fabric_ui::widgets::Icon>,
}

const PLUG_ICON: &str = "WEBUI-ICON-PLUG
M-30 -26Q-22 -26 -15 -26Q-7 -26 0 -26Q15 -26 30 -26Q40 -26 40 -16Q40 -2 40 12Q40 22 30 22Q15 22 0 22Q-15 22 -30 22Q-40 22 -40 12Q-40 -2 -40 -16Q-40 -26 -30 -26z
bi|M-18 -26Q-18 -46 -18 -66z
bi|M18 -26Q18 -46 18 -66z
bi|M0 22Q0 28 -1 33Q-4 42 -18 54Q-34 66 -34 70";

/// Menus (a menu bar and a context menu), a dialog and a confirm, toasts and notes by buttons,
/// dragging between two lists, a badge, and a Web UI icon.
fn menus(ui: &mut fabric_ui::Ui, s: &mut MenusDemo) {
    use fabric_ui::widgets::{Icon, Toast};
    use fabric_ui::Variant;
    if s.left.is_empty() && s.right.is_empty() {
        s.left = vec!["Apples".into(), "Pears".into(), "Plums".into()];
    }
    let icon = s.icon.get_or_insert_with(|| Icon::from_webui(PLUG_ICON).expect("the plug icon")).clone();
    ui.menu_bar(|ui| {
        ui.menu("File", |ui| {
            if ui.menu_item_shortcut("Rename…", "F2").clicked() {
                s.dialog = true;
            }
            if ui.menu_item("Delete…").clicked() {
                s.confirm = true;
            }
        });
        ui.menu("View", |ui| {
            ui.menu_check(&mut s.wrap, "Word wrap");
            ui.submenu("Zoom", |ui| {
                ui.menu_item_shortcut("Zoom in", "Ctrl+=");
                ui.menu_item_shortcut("Zoom out", "Ctrl+-");
            });
        });
    });
    let r = ui.button("Right-click me");
    ui.context_menu(&r, |ui| {
        if ui.menu_item_shortcut("Copy", "Ctrl+C").clicked() {
            ui.ctx().toast(Toast::success("Copied"));
        }
        ui.add_enabled(false, |ui| ui.menu_item("Paste"));
        ui.menu_separator();
        ui.menu_check(&mut s.wrap, "Word wrap");
    });
    ui.action_row(|ui| {
        let save = ui.button("Save");
        if save.clicked() {
            ui.action_note(&save, "Saved.", Variant::Success);
        }
        let check = ui.button("Check");
        if check.clicked() {
            ui.action_note(&check, "Two problems found.", Variant::Warning);
        }
        if ui.button("Toast").clicked() {
            ui.ctx().toast(Toast::new("A message that comes and goes"));
            s.unread += 1;
        }
    });
    ui.horizontal(|ui| {
        let inbox = ui.button("Inbox");
        ui.badge(&inbox, s.unread);
        if inbox.clicked() {
            s.unread = 0;
        }
        ui.icon(&icon, 24.0);
        let b = ui.icon_button(&icon, "Plugins");
        ui.tooltip(&b, "Plugins");
    });
    ui.columns(2, |col, ui| {
        let bg = ui.theme().group_bg;
        let (_, rect) = ui.frame(bg, 6.0, |ui| {
            let items = if col == 0 { &s.left } else { &s.right };
            ui.label(if col == 0 { "Drag from here" } else { "to here" });
            for (i, item) in items.iter().enumerate() {
                let r = ui.push_id(i, |ui| ui.button(item));
                ui.drag_source(&r, (col, i));
            }
            ui.allocate(vec2(10.0, 30.0));
        });
        if let Some((from, i)) = ui.drop_target::<(usize, usize)>(rect)
            && from != col
        {
            let item = if from == 0 { s.left.remove(i) } else { s.right.remove(i) };
            if col == 0 { s.left.push(item) } else { s.right.push(item) }
        }
    });
    ui.dialog(&mut s.dialog, "Rename", |ui| {
        ui.text_edit(&mut s.title, "New name");
    });
    if let Some(yes) = ui.confirm_dialog(&mut s.confirm, "Delete it?", "It goes to the trash.", "Delete", "Keep") {
        ui.ctx().toast(if yes { Toast::warning("Deleted") } else { Toast::new("Kept") });
    }
    ui.show_toasts();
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
    /// What the event loop waits for after the last frame.
    flow: ControlFlow,
    #[cfg(feature = "accesskit-winit")]
    access: Option<fabric_ui::winit_input::AccessKitWinit>,
}

impl App {
    fn draw(&mut self) {
        let Some(gpu) = &mut self.gpu else { return };
        let ppp = gpu.window.scale_factor() as f32;
        self.ctx.set_pixels_per_point(ppp);
        self.input.pixels_per_point = ppp;
        let size = vec2(gpu.config.width as f32 / ppp, gpu.config.height as f32 / ppp);
        #[cfg(feature = "accesskit-winit")]
        if let Some(a) = &self.access {
            a.add_requests(&mut self.input);
        }
        let input = self.input.take(self.start.elapsed().as_secs_f64());
        let d = &mut self.demo;
        self.ctx.begin_frame(input);
        {
            let panel = Rect::from_min_size(vec2(0.0, 0.0), vec2(380.0, size.y));
            let mut ui = self.ctx.ui(panel, "panel");
            ui.paint_background(panel);
            let inner = Rect::from_min_max(panel.min + vec2(10.0, 10.0), panel.max - vec2(10.0, 10.0));
            let mut ui = ui.child_ui(inner, fabric_ui::Direction::Vertical);
            ui.scroll_area("main", f32::INFINITY, |ui| {
                ui.heading("FabricUI demo");
                ui.tabs(&mut d.tab, &["Widgets", "Tree", "Lists", "About"]);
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
                        rich_text(ui, &mut d.opened_link);
                        text_tools(ui, &mut d.text_tools);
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
                    2 => lists(ui, &mut d.lists),
                    _ => {
                        ui.collapsing("What is this?", true, |ui| {
                            ui.wrapped_label("An immediate-mode widget library for desktop tools, drawn with wgpu.");
                        });
                        ui.columns(2, |i, ui| {
                            ui.label(if i == 0 { "Left column" } else { "Right column" });
                            ui.button("A button");
                        });
                        themes(ui, &mut d.look);
                        menus(ui, &mut d.menus);
                    }
                }
            });
        }
        let out = self.ctx.end_frame();
        self.input.apply_output(&gpu.window, &out, self.ctx.focused());
        if let Some(text) = &out.copied_text {
            copy_to_clipboard(text.clone());
        }
        #[cfg(feature = "accesskit-winit")]
        if let Some(a) = &mut self.access {
            a.update(&out, ppp, Vec2::ZERO);
        }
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
        gpu.queue.present(frame);
        // (Keys pressed with other modifiers, or after Tab, wait for a frame of their own)
        if out.needs_repaint || self.input.has_events() {
            gpu.window.request_redraw();
        }
        // Text left out for want of room in the glyph atlas: drawn again in a while
        self.flow = fabric_ui::winit_input::control_flow(&out, Instant::now());
        let _ = Color::WHITE;
        let _: Vec2 = Vec2::ZERO;
    }
}

/// Lists, tables, trees, split panes and tab bars.
fn lists(ui: &mut Ui, d: &mut ListsDemo) {
    let names: Vec<&str> = d.tabs.iter().map(|t| t.as_str()).collect();
    let r = ui.tab_bar("open files", &mut d.tab, &names, TabBarOptions { reorderable: true, closable: true, ..Default::default() });
    r.apply(&mut d.tabs, &mut d.tab);
    ui.split("files and table", SplitOptions::horizontal("Files and table", 150.0).height(260.0), |ui| {
        ui.scroll_area("tree", f32::INFINITY, |ui| {
            ui.tree("files", "Files", |ui| {
                for folder in ["src", "docs", "tests"] {
                    let r = ui.tree_node(folder, folder, d.tree == folder, true, folder == "src", |ui| {
                        for i in 0..4 {
                            let name = format!("{folder}/{i}.rs");
                            if ui.tree_node(&name, &format!("{i}.rs"), d.tree == name, false, false, |_| {}).clicked() {
                                d.tree = name;
                            }
                        }
                    });
                    if r.clicked() {
                        d.tree = folder.to_string();
                    }
                }
            });
        });
    }, |ui| {
        ui.virtual_list("files", ListOptions::new("Changed files", 50_000).multi_select(), &mut d.files, |ui, row| {
            ui.label(&format!("changed/file{:05}.rs", row.index));
        });
    });
    ui.label(&format!("{} files chosen", d.files.len()));
    let cols = [Column::new("name", "Name", 200.0), Column::new("size", "Size", 90.0)];
    let rows = &mut d.rows;
    let r = ui.table("sizes", ListOptions::new("Sizes", rows.len()).height(220.0), &cols, &mut d.sort, &mut d.table, |ui, c| {
        let (name, size) = &rows[c.row];
        match c.column {
            0 => ui.label(name),
            _ => ui.label(&size.to_string()),
        };
    });
    if r.sort_changed
        && let Some(s) = &d.sort {
            sort_rows(rows, s, &mut d.table);
        }
}

/// Sorts the table's rows as `sort` says, the selection kept on the same files (it holds row
/// numbers, which the sort moves).
fn sort_rows(rows: &mut [(String, u64)], sort: &TableSort, selection: &mut Selection) {
    let chosen: Vec<String> = selection.selected().filter_map(|i| rows.get(i)).map(|r| r.0.clone()).collect();
    let cursor = selection.cursor().and_then(|i| rows.get(i)).map(|r| r.0.clone());
    if sort.column == "name" {
        rows.sort_by(|a, b| a.0.cmp(&b.0));
    } else {
        rows.sort_by_key(|r| r.1);
    }
    if sort.direction == SortDirection::Descending {
        rows.reverse();
    }
    if chosen.is_empty() && cursor.is_none() {
        return;
    }
    let at: std::collections::HashMap<&str, usize> = rows.iter().enumerate().map(|(i, r)| (r.0.as_str(), i)).collect();
    let mut kept = Selection::new();
    for name in &chosen {
        kept.toggle(at[name.as_str()]);
    }
    kept.set_cursor(cursor.map(|c| at[c.as_str()]));
    *selection = kept;
}

impl ApplicationHandler for App {
    fn new_events(&mut self, _: &ActiveEventLoop, cause: StartCause) {
        if let (StartCause::ResumeTimeReached { .. }, Some(gpu)) = (cause, &self.gpu) {
            self.flow = ControlFlow::Wait;
            gpu.window.request_redraw();
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        el.set_control_flow(self.flow);
    }

    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.gpu.is_some() {
            return;
        }
        // (Shown once AccessKit's adapter is made, which must come first)
        let window = Arc::new(el.create_window(Window::default_attributes().with_title("FabricUI demo").with_visible(false)).unwrap());
        #[cfg(feature = "accesskit-winit")]
        {
            let w = window.clone();
            self.access = Some(fabric_ui::winit_input::AccessKitWinit::new(el, &window, move || w.request_redraw()));
        }
        window.set_visible(true);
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

    fn window_event(&mut self, el: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(gpu) = &mut self.gpu else { return };
        #[cfg(feature = "accesskit-winit")]
        if let Some(a) = &mut self.access {
            a.on_window_event(&gpu.window, &event);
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

/// Rich text: headings, bold, italic, inline code and links in one paragraph, and text that can
/// be selected and copied.
fn rich_text(ui: &mut Ui, opened: &mut String) {
    ui.panel("Rich text", |ui| {
        let rich = RichText::new()
            .heading("Running tests")
            .text("Run ")
            .code("cargo test")
            .text(" in the project, or see ")
            .link("the docs", "https://example.com/docs")
            .text(" for more. ")
            .bold("Bold")
            .text(", ")
            .italic("italic")
            .text(" and ")
            .strikethrough("struck")
            .text(" text wrap together. Select any of it and press Ctrl+C.")
            .selectable(true);
        if let Some(url) = ui.rich_label(&rich).clicked_link {
            *opened = url;
        }
        if !opened.is_empty() {
            ui.small(&format!("Opened {opened}"));
        }
        ui.selectable_label("A selectable label: drag, double-click a word, or triple-click to select.");
    });
}

/// Puts copied text on the system clipboard. winit has no clipboard, so the demo hands the text
/// to the desktop's own tool rather than adding a crate: wl-copy, xclip or xsel on Linux, pbcopy
/// on macOS, clip on Windows. Each is tried in turn until one takes the text, on a thread of its
/// own so a slow tool never holds up a frame: a single thread for all copies, taking them in order, so
/// an earlier copy that's slow can't land after a later one.
fn copy_to_clipboard(text: String) {
    static WORKER: std::sync::OnceLock<std::sync::mpsc::Sender<String>> = std::sync::OnceLock::new();
    let worker = WORKER.get_or_init(|| {
        copy_worker(|text| {
            if copy_with(clipboard_tools(), text).is_none() {
                eprintln!("No clipboard tool took the text (wl-copy, xclip, xsel, pbcopy or clip)");
            }
        })
    });
    let _ = worker.send(text);
}

/// Starts the thread that copies: `copy` runs for each text sent, in the order sent. Texts sent
/// while one is being copied are copied after it, and only the newest of them, since the
/// clipboard would hold only the last anyway.
fn copy_worker(copy: impl Fn(&str) + Send + 'static) -> std::sync::mpsc::Sender<String> {
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    std::thread::spawn(move || {
        while let Ok(mut text) = rx.recv() {
            while let Ok(newer) = rx.try_recv() {
                text = newer;
            }
            copy(&text);
        }
    });
    tx
}

/// The desktop's clipboard tools, each a program and its arguments, in the order tried.
fn clipboard_tools() -> &'static [(&'static str, &'static [&'static str])] {
    let tools: &'static [(&str, &[&str])] = if cfg!(windows) {
        &[("clip", &[])]
    } else if cfg!(target_os = "macos") {
        &[("pbcopy", &[])]
    } else if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        &[("wl-copy", &[]), ("xclip", &["-selection", "clipboard"]), ("xsel", &["--clipboard", "--input"])]
    } else {
        &[("xclip", &["-selection", "clipboard"]), ("xsel", &["--clipboard", "--input"])]
    };
    tools
}

/// `text` as `program` reads it: UTF-16 (little-endian, after its byte order mark) for Windows'
/// `clip`, which reads anything else in the console's code page, so text past ASCII was garbled
/// (2026-12-03); UTF-8 for the others.
fn tool_input(program: &str, text: &str) -> Vec<u8> {
    if program.eq_ignore_ascii_case("clip") {
        let mut out = vec![0xFF, 0xFE];
        out.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        return out;
    }
    text.as_bytes().to_vec()
}

/// Hands `text` to each of `tools` (a program and its arguments) in turn, until one reads it all
/// and exits successfully (wl-copy fails when it can't reach the compositor, say): the index of
/// the one that took it.
fn copy_with(tools: &[(&str, &[&str])], text: &str) -> Option<usize> {
    copy_through(tools, text, run_tool)
}

/// `copy_with`, each tool run by `run` (the program, its arguments and what it's given to read;
/// true when it read it all and exited successfully), so its tests run no programs.
fn copy_through(tools: &[(&str, &[&str])], text: &str, mut run: impl FnMut(&str, &[&str], &[u8]) -> bool) -> Option<usize> {
    tools.iter().position(|(program, args)| run(program, args, &tool_input(program, text)))
}

/// Runs `program` with `args`, writing `input` to it: whether it read it all and exited
/// successfully (false when it couldn't start).
fn run_tool(program: &str, args: &[&str], input: &[u8]) -> bool {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let Ok(mut child) = Command::new(program).args(args).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() else {
        return false;
    };
    // (Its input closed when written, so it can finish)
    let written = child.stdin.take().is_some_and(|mut stdin| stdin.write_all(input).is_ok());
    let exited = child.wait().is_ok_and(|status| status.success());
    written && exited
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorting_the_table_keeps_the_selection_on_its_files() {
        let mut rows: Vec<(String, u64)> = vec![("c.rs".into(), 1), ("a.rs".into(), 3), ("b.rs".into(), 2)];
        let mut sel = Selection::new();
        sel.select_only(0);
        sort_rows(&mut rows, &TableSort { column: "name".into(), direction: SortDirection::Ascending }, &mut sel);
        assert_eq!(rows.iter().map(|r| r.0.as_str()).collect::<Vec<_>>(), ["a.rs", "b.rs", "c.rs"]);
        assert_eq!(sel.selected().map(|i| rows[i].0.as_str()).collect::<Vec<_>>(), ["c.rs"]);
        assert_eq!(sel.cursor().map(|i| rows[i].0.as_str()), Some("c.rs"));
        // Several chosen, and the keyboard on one that isn't
        sel.toggle(0);
        sel.set_cursor(Some(1));
        sort_rows(&mut rows, &TableSort { column: "size".into(), direction: SortDirection::Descending }, &mut sel);
        assert_eq!(rows.iter().map(|r| r.0.as_str()).collect::<Vec<_>>(), ["a.rs", "b.rs", "c.rs"]);
        let mut names: Vec<&str> = sel.selected().map(|i| rows[i].0.as_str()).collect();
        names.sort();
        assert_eq!(names, ["a.rs", "c.rs"]);
        assert_eq!(sel.cursor().map(|i| rows[i].0.as_str()), Some("b.rs"));
        let mut none = Selection::new();
        sort_rows(&mut rows, &TableSort { column: "name".into(), direction: SortDirection::Descending }, &mut none);
        assert!(none.is_empty() && none.cursor().is_none());
    }

    #[test]
    fn copies_reach_the_clipboard_in_order_the_newest_last() {
        use std::sync::mpsc::channel;
        use std::sync::{Arc, Mutex};
        let copied = Arc::new(Mutex::new(Vec::<String>::new()));
        let (started_tx, started) = channel::<()>();
        let (release, release_rx) = channel::<()>();
        let release_rx = Mutex::new(release_rx);
        let (done_tx, done) = channel::<()>();
        let log = copied.clone();
        let worker = copy_worker(move |text| {
            if text == "first" {
                // A slow copy: it isn't finished until the test says so
                started_tx.send(()).unwrap();
                release_rx.lock().unwrap().recv().unwrap();
            }
            log.lock().unwrap().push(text.to_string());
            done_tx.send(()).unwrap();
        });
        worker.send("first".into()).unwrap();
        started.recv().unwrap();
        worker.send("second".into()).unwrap();
        worker.send("third".into()).unwrap();
        release.send(()).unwrap();
        done.recv().unwrap();
        done.recv().unwrap();
        assert_eq!(*copied.lock().unwrap(), ["first", "third"], "the slow copy first, then only the newest");
    }

    /// Windows' `clip` is given UTF-16 after its byte order mark, which it reads as Unicode;
    /// the others UTF-8 (2026-12-03: `clip` read UTF-8 in the console's code page).
    #[test]
    fn clip_is_given_utf16_and_the_others_utf8() {
        assert_eq!(tool_input("clip", "é😀"), vec![0xFF, 0xFE, 0xE9, 0x00, 0x3D, 0xD8, 0x00, 0xDE]);
        assert_eq!(tool_input("wl-copy", "é"), "é".as_bytes());
    }

    /// Each tool is run in turn, given the text in its own encoding, until one takes it all: a
    /// tool that can't start, fails, or reads it and then fails passes it on. The tools are
    /// stand-ins that say what a program would; `run_tool` runs the real ones.
    #[test]
    fn a_clipboard_tool_that_fails_passes_the_text_to_the_next() {
        let tools: [(&str, &[&str]); 4] = [("missing", &[]), ("fails", &["-x"]), ("reads-then-fails", &[]), ("clip", &[])];
        let text = "copied ".repeat(100_000);
        let mut ran = Vec::new();
        let took = copy_through(&tools, &text, |program, args, input| {
            ran.push((program.to_string(), args.len(), input.len()));
            program == "clip"
        });
        assert_eq!(took, Some(3));
        let utf8 = text.len();
        let utf16 = 2 + 2 * text.encode_utf16().count();
        assert_eq!(ran, [("missing".into(), 0, utf8), ("fails".into(), 1, utf8), ("reads-then-fails".into(), 0, utf8), ("clip".into(), 0, utf16)]);
        assert_eq!(copy_through(&tools[..3], &text, |_, _, _| false), None, "none took it");
    }
}

fn main() {
    let el = EventLoop::new().unwrap();
    let mut app = App {
        gpu: None,
        ctx: Context::new(),
        input: WinitInput::new(1.0),
        start: Instant::now(),
        demo: Demo { strength: 4.0, speed: 1.25, color: [0.3, 0.6, 0.9, 1.0], enabled: true, ..Default::default() },
        #[cfg(feature = "accesskit-winit")]
        access: None,
        flow: ControlFlow::Wait,
    };
    el.run_app(&mut app).unwrap();
}
