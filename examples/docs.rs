//! Makes the pictures, videos and code of Fabric UI's documentation on wyrdloom.com
//! (`/fabric-ui`): every example below is drawn by Fabric UI itself, without a window, and the
//! code shown beside each picture is cut from this file, so the two always match.
//!
//! `cargo run --release --example docs -- <out dir> [name ...]` writes, for each shot (or only
//! those named):
//! - `img/<name>.ppm`: a picture (PowerShell/CaptureDocs.ps1 turns these into WebP);
//! - `video/<name>.mp4` and `video/<name>.ppm` (its last frame, for the poster): a scripted
//!   interaction, with a pointer drawn where the "user" points (needs ffmpeg);
//! - `code/<name>.rs`: the code between `// docs:start <name>` and `// docs:end`, with the
//!   capture's own bookkeeping taken out (lines marked `// docs:hide`, and `t.at(name, ...)`,
//!   which only notes where a widget was drawn so a script can point at it).

#[path = "hello.rs"]
#[allow(dead_code)]
mod hello;

use fabric_ui::{ButtonState, ButtonStyle, Color, Context, CursorIcon, Direction, InputEvent, Key, Modifiers, Rect, Response, Sense, TextureId, Ui, UiInput, UiRenderer, Vec2, hsv_to_rgb, vec2};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};

/// Frames per second of the videos (and of the scripts' clock).
const FPS: f64 = 30.0;
/// Pixels per point: pictures and videos are drawn at twice their size in points, so they're
/// sharp on high-density screens.
const PPP: f32 = 2.0;
/// Space round each example, in points.
const PAD: f32 = 12.0;
/// How tall a picture may be before it's cut to its content, in points.
const TALLEST: f32 = 1400.0;

// ---------------------------------------------------------------------------------------------
// The app state the examples show and edit (`app` in the code on the site)
// ---------------------------------------------------------------------------------------------

struct Layer {
    id: u32,
    name: String,
    visible: bool,
}

struct App {
    clicks: u32,
    volume: f32,
    speed: f32,
    strength: f32,
    angle: f32,
    level: f32,
    levels: [f32; 3],
    name: String,
    search: String,
    notes: String,
    enabled: bool,
    shadows: bool,
    snap: bool,
    tool: usize,
    quality: usize,
    preset: usize,
    tab: usize,
    tint: [f32; 4],
    selected: usize,
    layers: Vec<Layer>,
    next_layer: u32,
    logo: TextureId,
}

impl App {
    fn new(logo: TextureId) -> App {
        let layers = ["Ground", "Water", "Trees"].iter().enumerate().map(|(i, n)| Layer { id: i as u32, name: n.to_string(), visible: true }).collect();
        App {
            clicks: 0,
            volume: 0.6,
            speed: 4.5,
            strength: 6.0,
            angle: 35.0,
            level: 0.55,
            levels: [0.7, 0.4, 0.25],
            name: String::new(),
            search: String::new(),
            notes: String::new(),
            enabled: true,
            shadows: false,
            snap: true,
            tool: 0,
            quality: 1,
            preset: 2,
            tab: 0,
            tint: [0.30, 0.55, 0.95, 1.0],
            selected: 0,
            layers,
            next_layer: 3,
            logo,
        }
    }
}

/// Where named widgets were drawn, so a script can point at them.
#[derive(Default)]
struct Targets(HashMap<String, Rect>);

impl Targets {
    /// Notes where `r`'s widget is, under `name`, and passes it on.
    fn at(&mut self, name: &str, r: Response) -> Response {
        self.0.insert(name.to_string(), r.rect);
        r
    }
    fn set(&mut self, name: &str, rect: Rect) {
        self.0.insert(name.to_string(), rect);
    }
}

// ---------------------------------------------------------------------------------------------
// The examples
// ---------------------------------------------------------------------------------------------

fn overview(ui: &mut Ui, app: &mut App, t: &mut Targets) {
    // docs:start overview
    ui.heading("Lighting");
    t.at("tabs", ui.tabs(&mut app.tab, &["Sun", "Sky", "Fog"]));
    ui.panel("Sun", |ui| {
        t.at("enabled", ui.checkbox(&mut app.enabled, "Enabled"));
        t.at("shadows", ui.toggle(&mut app.shadows, "Shadows"));
        t.at("strength", ui.slider(&mut app.strength, 0.0..=10.0, "Strength"));
        t.at("angle", ui.drag_value(&mut app.angle, 0.5, Some(0.0..=90.0), "Angle"));
        t.at("tint", ui.color_edit(&mut app.tint, "Color"));
    });
    ui.panel("Quality", |ui| {
        t.at("preset", ui.combo("Preset", &mut app.preset, &["Low", "Medium", "High", "Ultra"]));
        t.at("mode", ui.segmented(&mut app.tool, &["Fast", "Balanced", "Best"]));
        ui.horizontal(|ui| {
            if t.at("apply", ui.button("Apply")).clicked() {
                app.clicks += 1;
            }
            let danger = ui.theme().danger;
            ui.button_with("Reset", &danger, None);
        });
    });
    // docs:end
}

fn hello_example(ui: &mut Ui, app: &mut App, t: &mut Targets) {
    let mut h = hello::Hello { clicks: app.clicks, volume: app.volume };
    hello::hello_ui(ui, &mut h);
    app.clicks = h.clicks;
    app.volume = h.volume;
    // (Where its button and slider are: the third and fourth rows)
    let top = ui.max_rect().min;
    let row = ui.theme().row_height;
    let gap = ui.theme().item_spacing.y;
    let heading = ui.theme().heading_size * 1.45;
    let label = ui.theme().text_size * 1.45;
    t.set("button", Rect::from_min_size(top + vec2(0.0, heading + label + gap * 2.0), vec2(90.0, row)));
    t.set("slider", Rect::from_min_size(top + vec2(ui.max_rect().width() * 0.5, heading + label + row + gap * 3.0), vec2(ui.max_rect().width() * 0.5, row)));
}

// --- Text ---

fn label(ui: &mut Ui, app: &mut App, _t: &mut Targets) {
    // docs:start label
    ui.label("Hello, Fabric UI");
    ui.label(&format!("Saved {} times", app.clicks));
    // docs:end
}

fn heading(ui: &mut Ui, _app: &mut App, _t: &mut Targets) {
    // docs:start heading
    ui.heading("Lighting");
    ui.label("The sun, the sky and the fog.");
    // docs:end
}

fn small(ui: &mut Ui, app: &mut App, _t: &mut Targets) {
    // docs:start small
    ui.slider(&mut app.volume, 0.0..=1.0, "Volume");
    ui.small("0 is silent and 1 is full volume.");
    // docs:end
}

fn weak(ui: &mut Ui, _app: &mut App, _t: &mut Targets) {
    // docs:start weak
    ui.label("Models");
    ui.weak("There are no models in this folder yet.");
    // docs:end
}

fn colored_label(ui: &mut Ui, _app: &mut App, _t: &mut Targets) {
    // docs:start colored-label
    ui.colored_label(Color::rgb(0.95, 0.72, 0.25), "Unsaved changes");
    ui.colored_label(Color::rgb(0.95, 0.35, 0.3), "The file couldn't be read.");
    // docs:end
}

fn wrapped_label(ui: &mut Ui, _app: &mut App, _t: &mut Targets) {
    // docs:start wrapped-label
    ui.wrapped_label("A wrapped label flows onto as many lines as it needs to fit the width it's given, so a long description stays inside its panel.");
    // docs:end
}

fn separator(ui: &mut Ui, _app: &mut App, _t: &mut Targets) {
    // docs:start separator
    ui.label("Above the line");
    ui.separator();
    ui.label("Below the line");
    // docs:end
}

// --- Buttons ---

fn button(ui: &mut Ui, app: &mut App, t: &mut Targets) {
    // docs:start button
    if t.at("save", ui.button("Save")).clicked() {
        app.clicks += 1;
    }
    ui.label(&format!("Saved {} times", app.clicks));
    // docs:end
}

fn small_button(ui: &mut Ui, app: &mut App, t: &mut Targets) {
    // docs:start small-button
    ui.horizontal(|ui| {
        ui.label(&app.name);
        if t.at("rename", ui.small_button("Rename")).clicked() {
            app.name = format!("Layer {}", app.clicks + 2);
            app.clicks += 1;
        }
    });
    // docs:end
}

fn button_with(ui: &mut Ui, _app: &mut App, _t: &mut Targets) {
    // docs:start button-with
    let theme = ui.theme().clone();
    ui.horizontal(|ui| {
        ui.button_with("Normal", &theme.button, None);
        ui.button_with("Switched on", &theme.button_on, None);
        ui.button_with("Delete", &theme.danger, None);
    });
    let gold = ButtonStyle::from_color(Color::rgb(0.45, 0.28, 0.03), Color::WHITE);
    ui.button_with("Your own style, as wide as the row", &gold, Some(f32::INFINITY));
    // docs:end
}

fn selectable(ui: &mut Ui, app: &mut App, t: &mut Targets) {
    // docs:start selectable
    ui.horizontal(|ui| {
        for (i, name) in ["Move", "Rotate", "Scale"].iter().enumerate() {
            if t.at(name, ui.selectable(app.tool == i, name)).clicked() {
                app.tool = i;
            }
        }
    });
    // docs:end
}

// --- Choices ---

fn checkbox(ui: &mut Ui, app: &mut App, t: &mut Targets) {
    // docs:start checkbox
    t.at("snap", ui.checkbox(&mut app.snap, "Snap to grid"));
    ui.weak(if app.snap { "Models land on the grid." } else { "Models go where they're dropped." });
    // docs:end
}

fn toggle(ui: &mut Ui, app: &mut App, t: &mut Targets) {
    // docs:start toggle
    t.at("shadows", ui.toggle(&mut app.shadows, "Shadows"));
    ui.weak(if app.shadows { "Shadows are on." } else { "Shadows are off." });
    // docs:end
}

fn radio(ui: &mut Ui, app: &mut App, _t: &mut Targets) {
    // docs:start radio
    for (i, name) in ["Low", "Medium", "High"].iter().enumerate() {
        if ui.radio(app.quality == i, name).clicked() {
            app.quality = i;
        }
    }
    // docs:end
}

fn radio_value(ui: &mut Ui, app: &mut App, t: &mut Targets) {
    // docs:start radio-value
    ui.horizontal(|ui| {
        t.at("low", ui.radio_value(&mut app.quality, 0, "Low"));
        ui.radio_value(&mut app.quality, 1, "Medium");
        t.at("high", ui.radio_value(&mut app.quality, 2, "High"));
    });
    // docs:end
}

fn segmented(ui: &mut Ui, app: &mut App, t: &mut Targets) {
    // docs:start segmented
    t.at("tool", ui.segmented(&mut app.tool, &["Move", "Rotate", "Scale"]));
    // docs:end
}

// --- Values ---

fn slider(ui: &mut Ui, app: &mut App, t: &mut Targets) {
    // docs:start slider
    t.at("volume", ui.slider(&mut app.volume, 0.0..=1.0, "Volume"));
    t.at("strength", ui.slider(&mut app.strength, 0.0..=10.0, "Strength"));
    // docs:end
}

fn drag_value(ui: &mut Ui, app: &mut App, t: &mut Targets) {
    // docs:start drag-value
    t.at("speed", ui.drag_value(&mut app.speed, 0.1, Some(0.0..=20.0), "Speed"));
    t.at("angle", ui.drag_value(&mut app.angle, 0.5, None, "Angle"));
    // docs:end
}

fn combo(ui: &mut Ui, app: &mut App, t: &mut Targets) {
    // docs:start combo
    t.at("quality", ui.combo("Quality", &mut app.quality, &["Low", "Medium", "High"]));
    // docs:end
}

fn color_edit(ui: &mut Ui, app: &mut App, t: &mut Targets) {
    // docs:start color-edit
    t.at("tint", ui.color_edit(&mut app.tint, "Tint"));
    // docs:end
}

// --- Text fields ---

fn text_edit(ui: &mut Ui, app: &mut App, t: &mut Targets) {
    // docs:start text-edit
    let r = t.at("name", ui.text_edit(&mut app.name, "Name"));
    if r.lost_focus {
        app.clicks += 1;
    }
    ui.text_edit(&mut app.search, "Search…");
    ui.weak(&format!("Names entered: {}", app.clicks));
    // docs:end
}

fn text_edit_multiline(ui: &mut Ui, app: &mut App, t: &mut Targets) {
    // docs:start text-edit-multiline
    t.at("notes", ui.text_edit_multiline(&mut app.notes, "Notes", 3));
    // docs:end
}

// --- Other ---

fn tooltip(ui: &mut Ui, _app: &mut App, t: &mut Targets) {
    // docs:start tooltip
    let r = t.at("hover", ui.button("Hover me"));
    ui.tooltip(&r, "A tooltip shows once the pointer rests on its widget.");
    // docs:end
}

fn image(ui: &mut Ui, app: &mut App, _t: &mut Targets) {
    // docs:start image
    ui.horizontal(|ui| {
        ui.image(app.logo, vec2(64.0, 64.0));
        ui.vertical(|ui| {
            ui.label("Any wgpu texture");
            ui.small("registered with UiRenderer::register_texture");
        });
    });
    // docs:end
}

// --- Layout ---

fn horizontal(ui: &mut Ui, _app: &mut App, _t: &mut Targets) {
    // docs:start horizontal
    ui.horizontal(|ui| {
        ui.button("One");
        ui.button("Two");
        ui.button("Three");
    });
    // docs:end
}

fn horizontal_wrapped(ui: &mut Ui, _app: &mut App, _t: &mut Targets) {
    // docs:start horizontal-wrapped
    ui.horizontal_wrapped(|ui| {
        for word in ["grass", "sand", "stone", "snow", "water", "lava", "marsh", "basalt", "cloud", "ice"] {
            ui.small_button(word);
        }
    });
    // docs:end
}

fn vertical(ui: &mut Ui, app: &mut App, _t: &mut Targets) {
    // docs:start vertical
    ui.horizontal(|ui| {
        ui.image(app.logo, vec2(48.0, 48.0));
        ui.vertical(|ui| {
            ui.label("Ground");
            ui.small("128 tiles");
        });
        ui.vertical_sized(90.0, |ui| {
            ui.small_button("Open");
            ui.small_button("Rename");
        });
    });
    // docs:end
}

fn indent(ui: &mut Ui, _app: &mut App, _t: &mut Targets) {
    // docs:start indent
    ui.label("World");
    ui.indent(|ui| {
        ui.label("Layer 2");
        ui.indent(|ui| {
            ui.label("Level 16");
        });
    });
    // docs:end
}

fn columns(ui: &mut Ui, _app: &mut App, _t: &mut Targets) {
    // docs:start columns
    ui.columns(3, |i, ui| {
        ui.label(["Models", "Maps", "Sounds"][i]);
        ui.small(["128 files", "12 files", "64 files"][i]);
        ui.button("Open");
    });
    // docs:end
}

fn group(ui: &mut Ui, app: &mut App, _t: &mut Targets) {
    // docs:start group
    ui.group(|ui| {
        ui.label("Brush");
        ui.slider(&mut app.strength, 0.0..=10.0, "Size");
    });
    // docs:end
}

fn panel(ui: &mut Ui, app: &mut App, _t: &mut Targets) {
    // docs:start panel
    ui.panel("Brush", |ui| {
        ui.slider(&mut app.strength, 0.0..=10.0, "Size");
        ui.toggle(&mut app.shadows, "Pressure");
    });
    // docs:end
}

fn frame(ui: &mut Ui, _app: &mut App, _t: &mut Targets) {
    // docs:start frame
    let (_, rect) = ui.frame(Color::rgb(0.10, 0.03, 0.20), 10.0, |ui| {
        ui.label("Any color, any padding");
    });
    ui.small(&format!("The frame is {:.0} points tall", rect.height()));
    // docs:end
}

fn collapsing(ui: &mut Ui, _app: &mut App, t: &mut Targets) {
    // docs:start collapsing
    ui.collapsing("Open at first", true, |ui| {
        ui.label("Its open state is kept from frame to frame.");
    });
    let section = ui.collapsing("Closed at first", false, |ui| {
        ui.label("Hidden until it's opened.");
    });
    t.set("closed", section.header.rect); // docs:hide
    if section.open {
        ui.weak("The second section is open.");
    }
    // docs:end
}

fn tree_node(ui: &mut Ui, app: &mut App, t: &mut Targets) {
    // docs:start tree-node
    for (i, name) in ["Terrain", "Actors", "Lights"].iter().enumerate() {
        let row = ui.tree_node(i, name, app.selected == i, true, i == 0, |ui| {
            for j in 0..2 {
                let id = 10 + i * 10 + j;
                if ui.tree_node(id, &format!("{name} {}", j + 1), app.selected == id, false, false, |_| {}).clicked() {
                    app.selected = id;
                }
            }
        });
        t.at(&format!("node{i}"), row); // docs:hide
        if row.clicked() {
            app.selected = i;
        }
    }
    // docs:end
}

fn scroll_area(ui: &mut Ui, _app: &mut App, t: &mut Targets) {
    let top = ui.cursor(); // docs:hide
    // docs:start scroll-area
    ui.scroll_area("models", 200.0, |ui| {
        for i in 1..=40 {
            ui.label(&format!("Model {i}"));
        }
    });
    // docs:end
    t.set("list", Rect::from_min_size(top, vec2(ui.max_rect().width(), 200.0)));
}

fn tabs(ui: &mut Ui, app: &mut App, t: &mut Targets) {
    // docs:start tabs
    t.at("tabs", ui.tabs(&mut app.tab, &["Scene", "Models", "Sounds"]));
    ui.label(match app.tab {
        0 => "The scene's settings",
        1 => "The models in the project",
        _ => "The sounds in the project",
    });
    // docs:end
}

fn flow(ui: &mut Ui, app: &mut App, _t: &mut Targets) {
    // docs:start flow
    ui.flow("tools", 220.0, |ui| {
        for (i, name) in ["Sun", "Sky", "Fog", "Water", "Wind", "Rain"].iter().enumerate() {
            ui.panel(name, |ui| {
                for row in 0..=(i % 3) {
                    ui.slider(&mut app.levels[row], 0.0..=1.0, ["Strength", "Height", "Speed"][row]);
                }
            });
        }
    });
    // docs:end
}

fn enabled(ui: &mut Ui, app: &mut App, t: &mut Targets) {
    // docs:start enabled
    t.at("allow", ui.toggle(&mut app.enabled, "Editing allowed"));
    ui.add_enabled(app.enabled, |ui| {
        ui.slider(&mut app.volume, 0.0..=1.0, "Volume");
        ui.button("Apply");
    });
    // docs:end
}

fn lists(ui: &mut Ui, app: &mut App, t: &mut Targets) {
    // docs:start lists
    let mut remove = None;
    for (i, layer) in app.layers.iter_mut().enumerate() {
        // The layer's own id, so its widgets keep their state when the rows above it go
        ui.push_id(layer.id, |ui| {
            ui.horizontal(|ui| {
                t.at(&format!("show{i}"), ui.checkbox(&mut layer.visible, &layer.name));
                if t.at(&format!("remove{i}"), ui.small_button("Remove")).clicked() {
                    remove = Some(i);
                }
            });
        });
    }
    if let Some(i) = remove {
        app.layers.remove(i);
    }
    if t.at("add", ui.button("Add layer")).clicked() {
        app.layers.push(Layer { id: app.next_layer, name: format!("Layer {}", app.next_layer + 1), visible: true });
        app.next_layer += 1;
    }
    // docs:end
}

fn theme_body(ui: &mut Ui, app: &mut App, _t: &mut Targets) {
    ui.heading("Brush");
    ui.tabs(&mut app.tab, &["Paint", "Fill", "Erase"]);
    ui.panel("Settings", |ui| {
        ui.slider(&mut app.strength, 0.0..=10.0, "Size");
        ui.toggle(&mut app.shadows, "Pressure");
        ui.segmented(&mut app.tool, &["Square", "Round"]);
        ui.combo("Layer", &mut app.quality, &["Ground", "Water", "Trees"]);
        ui.horizontal(|ui| {
            ui.button("Apply");
            let danger = ui.theme().danger;
            ui.button_with("Clear", &danger, None);
        });
    });
}

fn no_setup(_ctx: &mut Context) {}

fn custom_theme(ctx: &mut Context) {
    // docs:start theme-custom
    let theme = &mut ctx.theme;
    theme.panel_bg = Color::rgb(0.006, 0.005, 0.012);
    theme.group_bg = Color::rgb(0.026, 0.017, 0.062);
    theme.header_bg = Color::rgb(0.07, 0.017, 0.16);
    theme.text = Color::rgb(0.95, 0.92, 0.85);
    theme.accent = Color::rgb(0.76, 0.57, 0.20);
    theme.field_bg = Color::rgb(0.003, 0.002, 0.006);
    theme.field_border_focused = theme.accent;
    theme.selection = theme.accent.alpha(0.4);
    theme.button = ButtonStyle::from_color(Color::rgb(0.024, 0.17, 0.04), Color::WHITE);
    theme.button_on = ButtonStyle::from_color(Color::rgb(0.21, 0.03, 0.26), Color::WHITE);
    theme.radius = 0.0;
    theme.row_height = 26.0;
    // docs:end
}

// docs:start custom
/// A meter of lit cells, set by clicking or dragging along it.
fn meter(ui: &mut Ui, value: &mut f32, text: &str) -> Response {
    let width = ui.available_width();
    let mut r = ui.allocate_response(vec2(width, 28.0), Sense::DRAG);
    if r.is_pointer_down {
        if let Some(p) = ui.pointer() {
            *value = ((p.x - r.rect.min.x) / r.rect.width()).clamp(0.0, 1.0);
            r.changed = true;
        }
    }
    if r.hovered {
        ui.set_cursor_icon(CursorIcon::PointingHand);
    }
    let theme = ui.theme().clone();
    ui.paint_rect(r.rect, theme.field_bg, theme.radius);
    let cells = 20;
    let gap = 2.0;
    let cell_width = (r.rect.width() - gap * (cells + 1) as f32) / cells as f32;
    let lit = (*value * cells as f32).round() as usize;
    for i in 0..cells {
        let x = r.rect.min.x + gap + i as f32 * (cell_width + gap);
        let cell = Rect::from_min_size(vec2(x, r.rect.min.y + gap), vec2(cell_width, r.rect.height() - gap * 2.0));
        let hue = 0.33 * (1.0 - i as f32 / cells as f32);
        let [red, green, blue] = hsv_to_rgb(hue, 0.85, if i < lit { 0.95 } else { 0.22 });
        ui.paint_rect(cell, Color::rgb(red, green, blue), 2.0);
    }
    let galley = ui.layout_text(text, theme.small_text_size, None);
    let at = r.rect.min + vec2(8.0, (r.rect.height() - galley.size.y) * 0.5);
    let backing = Rect::from_min_size(at - vec2(4.0, 1.0), galley.size + vec2(8.0, 2.0));
    ui.paint_rect(backing, Color::BLACK.alpha(0.7), 3.0);
    ui.paint_galley(at, &galley, Color::WHITE);
    r
}
// docs:end

fn custom(ui: &mut Ui, app: &mut App, t: &mut Targets) {
    // docs:start custom-use
    ui.heading("Mixer");
    if t.at("meter", meter(ui, &mut app.level, "Level")).changed() {
        app.volume = app.level;
    }
    ui.label(&format!("Level: {:.0}%", app.level * 100.0));
    // docs:end
}

// ---------------------------------------------------------------------------------------------
// Scripts: what the "user" does in a video (or before a picture)
// ---------------------------------------------------------------------------------------------

#[derive(Clone)]
enum Step {
    /// Moves the pointer, over `secs`, to a point on a target: `fx` and `fy` of the way across
    /// and down its rect, then `dx`, `dy` points further.
    Move { target: String, fx: f32, fy: f32, dx: f32, dy: f32, secs: f64 },
    Down,
    Up,
    Wait(f64),
    Type(String),
    Key(Key),
    /// Wheel movement in points, spread over `secs`.
    Wheel(f32, f64),
}

fn to(target: &str, fx: f32, fy: f32, secs: f64) -> Step {
    Step::Move { target: target.into(), fx, fy, dx: 0.0, dy: 0.0, secs }
}
fn to_off(target: &str, fx: f32, fy: f32, dx: f32, dy: f32, secs: f64) -> Step {
    Step::Move { target: target.into(), fx, fy, dx, dy, secs }
}
/// A click where the pointer is: down, held a moment, up, and a moment to see it.
fn click() -> Vec<Step> {
    vec![Step::Down, Step::Wait(0.08), Step::Up, Step::Wait(0.35)]
}
/// Moves to a target and clicks it.
fn click_at(target: &str, fx: f32, fy: f32) -> Vec<Step> {
    let mut v = vec![to(target, fx, fy, 0.55)];
    v.extend(click());
    v
}
/// Holds the button down at a point on a target, drags to another point on it, and lets go.
fn drag(target: &str, from: (f32, f32), path: &[(f32, f32, f64)]) -> Vec<Step> {
    let mut v = vec![to(target, from.0, from.1, 0.55), Step::Wait(0.15), Step::Down, Step::Wait(0.12)];
    for &(fx, fy, secs) in path {
        v.push(to(target, fx, fy, secs));
    }
    v.extend([Step::Wait(0.12), Step::Up, Step::Wait(0.4)]);
    v
}

/// Smootherstep: every movement eases in and out.
fn ease(t: f64) -> f32 {
    let t = t.clamp(0.0, 1.0);
    (t * t * t * (t * (t * 6.0 - 15.0) + 10.0)) as f32
}

/// Plays a script one frame at a time.
struct Player {
    steps: std::collections::VecDeque<Step>,
    pointer: Vec2,
    primary: bool,
    frame: u64,
    /// The step under way: a move (from, to, first and last frame), a wait (last frame),
    /// typing (text left), or the wheel (points per frame, last frame).
    moving: Option<(Vec2, Vec2, u64, u64)>,
    waiting: Option<u64>,
    typing: Option<(Vec<char>, u64)>,
    wheeling: Option<(f32, u64)>,
}

impl Player {
    fn new(steps: Vec<Step>, pointer: Vec2) -> Player {
        Player { steps: steps.into(), pointer, primary: false, frame: 0, moving: None, waiting: None, typing: None, wheeling: None }
    }

    fn busy(&self) -> bool {
        self.moving.is_some() || self.waiting.is_some() || self.typing.is_some() || self.wheeling.is_some()
    }

    fn done(&self) -> bool {
        !self.busy() && self.steps.is_empty()
    }

    /// The next frame's input.
    fn next(&mut self, targets: &Targets) -> UiInput {
        let was_down = self.primary;
        let mut events = Vec::new();
        let mut wheel = Vec2::ZERO;
        let f = self.frame;
        // Start steps until one takes this frame
        while !self.busy() {
            let Some(step) = self.steps.pop_front() else { break };
            match step {
                Step::Move { target, fx, fy, dx, dy, secs } => {
                    let r = *targets.0.get(&target).unwrap_or_else(|| panic!("no target named {target}"));
                    let to = vec2(r.min.x + r.width() * fx + dx, r.min.y + r.height() * fy + dy);
                    let frames = ((secs * FPS).round() as u64).max(1);
                    self.moving = Some((self.pointer, to, f, f + frames));
                }
                Step::Down => {
                    self.primary = true;
                    break;
                }
                Step::Up => {
                    self.primary = false;
                    break;
                }
                Step::Wait(secs) => self.waiting = Some(f + ((secs * FPS).round() as u64).max(1)),
                Step::Type(text) => self.typing = Some((text.chars().collect(), f)),
                Step::Key(key) => {
                    events.push(InputEvent::Key(key));
                    break;
                }
                Step::Wheel(points, secs) => {
                    let frames = ((secs * FPS).round() as u64).max(1);
                    self.wheeling = Some((points / frames as f32, f + frames));
                }
            }
        }
        if let Some((from, to, start, end)) = self.moving {
            let t = (f + 1 - start) as f64 / (end - start) as f64;
            self.pointer = from + (to - from) * ease(t);
            if f + 1 >= end {
                self.moving = None;
            }
        }
        if let Some(end) = self.waiting {
            if f + 1 >= end {
                self.waiting = None;
            }
        }
        if let Some((chars, next)) = &mut self.typing {
            // A key about every 70 ms
            if f >= *next {
                if let Some(c) = (!chars.is_empty()).then(|| chars.remove(0)) {
                    events.push(InputEvent::Text(c.to_string()));
                }
                *next = f + 2;
            }
            if chars.is_empty() {
                self.typing = None;
            }
        }
        if let Some((per_frame, end)) = self.wheeling {
            wheel.y = per_frame;
            if f + 1 >= end {
                self.wheeling = None;
            }
        }
        self.frame += 1;
        UiInput {
            pointer: Some(self.pointer),
            primary: ButtonState { down: self.primary, pressed: self.primary && !was_down, released: !self.primary && was_down },
            secondary: ButtonState::default(),
            wheel,
            modifiers: Modifiers::default(),
            events,
            time: f as f64 / FPS,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The shots
// ---------------------------------------------------------------------------------------------

type Body = fn(&mut Ui, &mut App, &mut Targets);

struct Shot {
    name: &'static str,
    /// Width in points, and height (None: a picture as tall as what's in it).
    width: f32,
    height: Option<f32>,
    video: bool,
    /// Draw the pointer (always in videos).
    pointer: bool,
    setup: fn(&mut Context),
    prepare: fn(&mut App),
    body: Body,
    script: Vec<Step>,
}

fn shot(name: &'static str, width: f32, body: Body) -> Shot {
    Shot { name, width, height: None, video: false, pointer: false, setup: no_setup, prepare: |_| {}, body, script: Vec::new() }
}

/// A video; `height` None: as tall as the content gets while the script plays.
fn video(name: &'static str, width: f32, height: Option<f32>, body: Body, script: Vec<Vec<Step>>) -> Shot {
    let mut steps: Vec<Step> = vec![Step::Wait(0.5)];
    steps.extend(script.into_iter().flatten());
    steps.push(Step::Wait(0.8));
    Shot { name, width, height, video: true, pointer: true, setup: no_setup, prepare: |_| {}, body, script: steps }
}

/// The steps of a script with every move shifted `dx` points across.
fn nudge(steps: Vec<Step>, dx: f32) -> Vec<Step> {
    steps
        .into_iter()
        .map(|s| match s {
            Step::Move { target, fx, fy, dy, secs, .. } => Step::Move { target, fx, fy, dx, dy, secs },
            s => s,
        })
        .collect()
}

fn shots() -> Vec<Shot> {
    const W: f32 = 340.0;
    vec![
        // The overview
        shot("overview", 420.0, overview),
        video(
            "overview-tour",
            420.0,
            Some(480.0),
            overview,
            vec![
                click_at("shadows", 0.08, 0.5),
                drag("strength", (0.25, 0.5), &[(0.85, 0.5, 0.9)]),
                drag("angle", (0.5, 0.5), &[(0.8, 0.5, 0.7)]),
                click_at("preset", 0.5, 0.5),
                vec![to_off("preset", 0.5, 1.0, 0.0, 79.0, 0.5)],
                click(),
                click_at("mode", 0.83, 0.5),
                click_at("tabs", 0.5, 0.5),
            ],
        ),
        // Getting started
        Shot { prepare: |app| app.clicks = 3, ..shot("hello", W, hello_example) },
        video("hello-click", W, None, hello_example, vec![click_at("button", 0.5, 0.5), click(), click(), drag("slider", (0.4, 0.5), &[(0.9, 0.5, 0.8), (0.2, 0.5, 0.9)])]),
        // Text
        Shot { prepare: |app| app.clicks = 2, ..shot("label", W, label) },
        shot("heading", W, heading),
        shot("small", W, small),
        shot("weak", W, weak),
        shot("colored-label", W, colored_label),
        shot("wrapped-label", 300.0, wrapped_label),
        shot("separator", W, separator),
        // Buttons
        shot("button", W, button),
        video("button-click", W, None, button, vec![click_at("save", 0.5, 0.5), click(), click()]),
        Shot { prepare: |app| app.name = "Layer 1".into(), ..shot("small-button", W, small_button) },
        Shot { prepare: |app| app.name = "Layer 1".into(), ..video("small-button-click", W, None, small_button, vec![click_at("rename", 0.5, 0.5), click()]) },
        shot("button-with", W, button_with),
        shot("selectable", W, selectable),
        video("selectable-click", W, None, selectable, vec![click_at("Rotate", 0.5, 0.5), click_at("Scale", 0.5, 0.5), click_at("Move", 0.5, 0.5)]),
        // Choices
        shot("checkbox", W, checkbox),
        video("checkbox-click", W, None, checkbox, vec![click_at("snap", 0.06, 0.5), click()]),
        shot("toggle", W, toggle),
        video("toggle-click", W, None, toggle, vec![click_at("shadows", 0.06, 0.5), click()]),
        shot("radio", W, radio),
        shot("radio-value", W, radio_value),
        video("radio-value-click", W, None, radio_value, vec![click_at("high", 0.1, 0.5), click_at("low", 0.1, 0.5)]),
        shot("segmented", W, segmented),
        video("segmented-click", W, None, segmented, vec![click_at("tool", 0.5, 0.5), click_at("tool", 0.83, 0.5), click_at("tool", 0.17, 0.5)]),
        // Values
        shot("slider", 380.0, slider),
        video("slider-drag", 380.0, None, slider, vec![drag("volume", (0.6, 0.5), &[(0.95, 0.5, 0.7), (0.15, 0.5, 1.0)]), drag("strength", (0.6, 0.5), &[(0.3, 0.5, 0.8)])]),
        shot("drag-value", 380.0, drag_value),
        video("drag-value-drag", 380.0, None, drag_value, vec![drag("speed", (0.5, 0.5), &[(0.9, 0.5, 1.0), (0.6, 0.5, 0.6)]), drag("angle", (0.5, 0.5), &[(0.2, 0.5, 0.9)])]),
        shot("combo", 380.0, combo),
        Shot { height: Some(150.0), script: [to("quality", 0.5, 0.5, 0.1)].into_iter().chain(click()).collect(), ..shot("combo-open", 380.0, combo) },
        video("combo-pick", 380.0, Some(150.0), combo, vec![click_at("quality", 0.5, 0.5), vec![to_off("quality", 0.5, 1.0, 0.0, 76.0, 0.5)], click()]),
        shot("color-edit", 380.0, color_edit),
        video(
            "color-edit-pick",
            380.0,
            Some(240.0),
            color_edit,
            vec![
                click_at("tint", 0.5, 0.5),
                vec![to_off("tint", 0.3, 1.0, 0.0, 40.0, 0.5), Step::Down, Step::Wait(0.1), to_off("tint", 0.75, 1.0, 0.0, 30.0, 0.8), to_off("tint", 0.6, 1.0, 0.0, 70.0, 0.6), Step::Up, Step::Wait(0.3)],
                vec![to_off("tint", 1.0, 1.0, -14.0, 60.0, 0.5), Step::Down, Step::Wait(0.1), to_off("tint", 1.0, 1.0, -14.0, 100.0, 0.9), to_off("tint", 1.0, 1.0, -14.0, 80.0, 0.5), Step::Up, Step::Wait(0.3)],
            ],
        ),
        // Text fields
        Shot { prepare: |app| app.name = "Faryn".into(), ..shot("text-edit", W, text_edit) },
        video("text-edit-typing", W, None, text_edit, vec![click_at("name", 0.5, 0.5), vec![Step::Type("Wyrdloom".into()), Step::Wait(0.3), Step::Key(Key::Enter), Step::Wait(0.5)]]),
        Shot { prepare: |app| app.notes = "Text comes from real fonts, wrapped to the field.".into(), ..shot("text-edit-multiline", W, text_edit_multiline) },
        video("text-edit-multiline-typing", W, None, text_edit_multiline, vec![click_at("notes", 0.5, 0.3), vec![Step::Type("Text comes from real fonts, wrapped to the field.".into()), Step::Wait(0.6)]]),
        // Other
        Shot { height: Some(110.0), pointer: true, script: vec![to("hover", 0.6, 0.6, 0.1), Step::Wait(0.9)], ..shot("tooltip", 460.0, tooltip) },
        video("tooltip-hover", 460.0, Some(110.0), tooltip, vec![vec![to("hover", 0.6, 0.6, 0.6), Step::Wait(1.6)]]),
        shot("image", W, image),
        // Layout
        shot("horizontal", W, horizontal),
        shot("horizontal-wrapped", W, horizontal_wrapped),
        shot("vertical", W, vertical),
        shot("indent", W, indent),
        shot("columns", 380.0, columns),
        shot("group", W, group),
        shot("panel", W, panel),
        shot("frame", W, frame),
        shot("collapsing", W, collapsing),
        video("collapsing-click", W, Some(150.0), collapsing, vec![click_at("closed", 0.5, 0.5), click_at("closed", 0.5, 0.5)]),
        shot("tree-node", W, tree_node),
        video("tree-node-click", W, Some(250.0), tree_node, vec![nudge(click_at("node1", 0.0, 0.5), -9.0), click_at("node1", 0.5, 0.5), click_at("node0", 0.5, 0.5)]),
        video("scroll-area", W, None, scroll_area, vec![vec![to("list", 0.4, 0.5, 0.6), Step::Wait(0.2), Step::Wheel(-420.0, 1.4), Step::Wait(0.4)], nudge(drag("list", (1.0, 0.5), &[(1.0, 0.1, 0.9)]), -4.0)]),
        shot("scroll-area", W, scroll_area),
        Shot { prepare: |app| app.tab = 1, ..shot("tabs", W, tabs) },
        video("tabs-click", W, None, tabs, vec![click_at("tabs", 0.5, 0.5), click_at("tabs", 0.85, 0.5), click_at("tabs", 0.15, 0.5)]),
        Shot { script: vec![Step::Wait(0.1)], ..shot("flow", 760.0, flow) },
        Shot { prepare: |app| app.enabled = false, ..shot("enabled", W, enabled) },
        video("enabled-click", W, None, enabled, vec![click_at("allow", 0.06, 0.5), click()]),
        video("lists", W, None, lists, vec![click_at("show1", 0.06, 0.5), click_at("remove0", 0.5, 0.5), click_at("add", 0.5, 0.5)]),
        // Theming and custom widgets
        shot("theme-default", W, theme_body),
        Shot { setup: custom_theme, ..shot("theme-custom", W, theme_body) },
        shot("custom", W, custom),
        video("custom-drag", W, None, custom, vec![drag("meter", (0.55, 0.5), &[(0.95, 0.5, 0.8), (0.1, 0.5, 1.2), (0.7, 0.5, 0.8)])]),
    ]
}

// ---------------------------------------------------------------------------------------------
// Drawing without a window
// ---------------------------------------------------------------------------------------------

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
}

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

/// A small texture for the image example: a voxel-like grid of the studio's colors.
fn logo_texture(gpu: &Gpu) -> wgpu::TextureView {
    let size = 64u32;
    let colors = [[0x2b, 0x72, 0x38], [0x2a, 0x50, 0xb0], [0x7d, 0x2f, 0x8c], [0xe2, 0xc7, 0x7a]];
    let mut pixels = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let (cx, cy) = (x / 16, y / 16);
            let c = colors[((cx + cy * 3) % 4) as usize];
            let edge = x % 16 == 0 || y % 16 == 0;
            let shade = if edge { 0.55 } else { 1.0 - (x % 16 + y % 16) as f32 / 64.0 };
            pixels.extend([(c[0] as f32 * shade) as u8, (c[1] as f32 * shade) as u8, (c[2] as f32 * shade) as u8, 255]);
        }
    }
    let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("logo"),
        size: wgpu::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    gpu.queue.write_texture(
        wgpu::TexelCopyTextureInfo { texture: &texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
        &pixels,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(size * 4), rows_per_image: Some(size) },
        wgpu::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
    );
    texture.create_view(&Default::default())
}

/// The pointer: an arrow outlined in black, with a ring at its tip while the button is held.
fn draw_pointer(ui: &mut Ui, p: Vec2, down: bool) {
    let head = [vec2(0.0, 0.0), vec2(0.0, 17.0), vec2(12.0, 12.0), vec2(12.0, 12.0)];
    let stem = [vec2(4.0, 11.5), vec2(7.2, 10.2), vec2(10.6, 18.2), vec2(7.4, 19.6)];
    if down {
        let ring = Rect::from_min_max(p - vec2(11.0, 11.0), p + vec2(11.0, 11.0));
        ui.paint_rect(ring, Color::rgba(1.0, 0.85, 0.35, 0.25), 11.0);
        ui.paint_stroke(ring, Color::rgba(1.0, 0.85, 0.35, 0.9), 11.0, 2.0);
    }
    let at = |shape: [Vec2; 4], o: Vec2| shape.map(|c| p + c + o);
    for (dx, dy) in [(-1.3, 0.0), (1.3, 0.0), (0.0, -1.3), (0.0, 1.3), (-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
        ui.paint_corners(at(head, vec2(dx, dy)), Color::BLACK);
        ui.paint_corners(at(stem, vec2(dx, dy)), Color::BLACK);
    }
    ui.paint_corners(at(head, Vec2::ZERO), Color::WHITE);
    ui.paint_corners(at(stem, Vec2::ZERO), Color::WHITE);
}

struct Canvas {
    target: wgpu::Texture,
    view: wgpu::TextureView,
    readback: wgpu::Buffer,
    width: u32,
    height: u32,
    bytes_per_row: u32,
}

impl Canvas {
    fn new(gpu: &Gpu, width: u32, height: u32) -> Canvas {
        let target = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = target.create_view(&Default::default());
        let bytes_per_row = (width * 4).next_multiple_of(256);
        let readback = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: (bytes_per_row * height) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        Canvas { target, view, readback, width, height, bytes_per_row }
    }

    /// Draws the UI (and the pointer over it) and reads back the top `rows` rows as RGB.
    fn draw(&self, gpu: &Gpu, renderers: [&mut UiRenderer; 2], ctxs: [&mut Context; 2], outs: [&fabric_ui::FrameOutput; 2], rows: u32) -> Vec<u8> {
        let size = [self.width, self.height];
        let [r0, r1] = renderers;
        let [c0, c1] = ctxs;
        r0.prepare(&gpu.device, &gpu.queue, &mut c0.fonts, outs[0], size, PPP);
        r1.prepare(&gpu.device, &gpu.queue, &mut c1.fonts, outs[1], size, PPP);
        let mut enc = gpu.device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.view,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
                    depth_slice: None,
                })],
                ..Default::default()
            });
            r0.paint(&mut pass, size);
            r1.paint(&mut pass, size);
        }
        enc.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo { texture: &self.target, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            wgpu::TexelCopyBufferInfo { buffer: &self.readback, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(self.bytes_per_row), rows_per_image: Some(self.height) } },
            wgpu::Extent3d { width: self.width, height: self.height, depth_or_array_layers: 1 },
        );
        gpu.queue.submit([enc.finish()]);
        self.readback.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        gpu.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let mut rgb = Vec::with_capacity((self.width * rows * 3) as usize);
        {
            let data = self.readback.slice(..).get_mapped_range();
            for y in 0..rows.min(self.height) {
                for x in 0..self.width {
                    let i = (y * self.bytes_per_row + x * 4) as usize;
                    rgb.extend_from_slice(&data[i..i + 3]);
                }
            }
        }
        self.readback.unmap();
        rgb
    }
}

fn write_ppm(path: &Path, width: u32, height: u32, rgb: &[u8]) {
    let mut ppm = format!("P6\n{width} {height}\n255\n").into_bytes();
    ppm.extend_from_slice(rgb);
    std::fs::write(path, ppm).unwrap();
}

/// Runs a shot: a picture, or a video piped to ffmpeg frame by frame.
/// Runs a shot. A video without a height is played through once unseen first, to find how tall
/// its content gets.
fn run(gpu: &Gpu, logo: &wgpu::TextureView, shot: &Shot, out: &Path) {
    let height = match (shot.video, shot.height) {
        (true, None) => {
            let tallest = play(gpu, logo, shot, out, TALLEST, true);
            // (An even number of pixels: the video encoder needs one)
            (((tallest + PAD) * PPP / 2.0).ceil() * 2.0) / PPP
        }
        (_, h) => h.unwrap_or(TALLEST),
    };
    play(gpu, logo, shot, out, height, false);
}

/// Plays a shot at `height` points: draws it (unless `measure`), and returns how far down its
/// content reached.
fn play(gpu: &Gpu, logo: &wgpu::TextureView, shot: &Shot, out: &Path, height: f32, measure: bool) -> f32 {
    let width = shot.width;
    let (pw, ph) = ((width * PPP) as u32, (height * PPP) as u32);
    let canvas = Canvas::new(gpu, pw, ph);
    let mut renderer = UiRenderer::new(&gpu.device, FORMAT);
    let mut pointer_renderer = UiRenderer::new(&gpu.device, FORMAT);
    let logo_id = renderer.register_texture(&gpu.device, logo);
    let mut ctx = Context::new();
    ctx.set_pixels_per_point(PPP);
    (shot.setup)(&mut ctx);
    let mut pointer_ctx = Context::new();
    pointer_ctx.set_pixels_per_point(PPP);
    let mut app = App::new(logo_id);
    (shot.prepare)(&mut app);
    let mut targets = Targets::default();
    let screen = Rect::from_min_size(Vec2::ZERO, vec2(width, height));
    // The pointer starts in the margin, over nothing, until the script moves it
    let mut player = Player::new(shot.script.clone(), vec2(2.0, 22.0));
    let mut used = Rect::NOTHING;
    let frame = |ctx: &mut Context, input: UiInput, targets: &mut Targets, app: &mut App, used: &mut Rect| {
        ctx.run(input, screen, |ui| {
            let bg = ui.theme().panel_bg;
            ui.paint_rect(screen, bg, 0.0);
            let mut inner = ui.child_ui(screen.expand(-PAD), Direction::Vertical);
            (shot.body)(&mut inner, app, targets);
            *used = inner.used_rect();
        })
    };
    // Two frames to lay out (where the targets are, how tall the flow's panels are)
    for _ in 0..2 {
        frame(&mut ctx, UiInput { pointer: Some(player.pointer), ..Default::default() }, &mut targets, &mut app, &mut used);
    }
    let pointer_frame = |pointer_ctx: &mut Context, p: Vec2, down: bool| pointer_ctx.run(UiInput::default(), screen, |ui| draw_pointer(ui, p, down));
    let empty = fabric_ui::FrameOutput::default();

    if measure {
        let mut tallest = used.max.y;
        while !player.done() {
            let input = player.next(&targets);
            frame(&mut ctx, input, &mut targets, &mut app, &mut used);
            tallest = tallest.max(used.max.y);
        }
        return tallest;
    }
    if shot.video {
        let path = out.join("video").join(format!("{}.mp4", shot.name));
        let mut ffmpeg = std::process::Command::new("ffmpeg")
            .args(["-y", "-loglevel", "error", "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", &format!("{pw}x{ph}"), "-r", &FPS.to_string(), "-i", "-"])
            .args(["-c:v", "libx264", "-preset", "slow", "-crf", "18", "-pix_fmt", "yuv420p", "-movflags", "+faststart"])
            .arg(&path)
            .stdin(std::process::Stdio::piped())
            .spawn()
            .expect("ffmpeg must be installed to make the videos");
        let mut last = Vec::new();
        let mut stdin = ffmpeg.stdin.take().unwrap();
        while !player.done() {
            let input = player.next(&targets);
            let out = frame(&mut ctx, input, &mut targets, &mut app, &mut used);
            let pout = pointer_frame(&mut pointer_ctx, player.pointer, player.primary);
            last = canvas.draw(gpu, [&mut renderer, &mut pointer_renderer], [&mut ctx, &mut pointer_ctx], [&out, &pout], ph);
            stdin.write_all(&last).unwrap();
        }
        drop(stdin);
        assert!(ffmpeg.wait().unwrap().success(), "ffmpeg failed on {}", shot.name);
        write_ppm(&out.join("video").join(format!("{}.ppm", shot.name)), pw, ph, &last);
        println!("video {} ({pw}x{ph}, {} frames)", shot.name, player.frame);
    } else {
        // The script plays out, then two more frames for what it opened to settle
        let mut out_frame = empty.clone();
        while !player.done() {
            let input = player.next(&targets);
            out_frame = frame(&mut ctx, input, &mut targets, &mut app, &mut used);
        }
        for _ in 0..2 {
            let input = player.next(&targets);
            out_frame = frame(&mut ctx, input, &mut targets, &mut app, &mut used);
        }
        let pout = if shot.pointer { pointer_frame(&mut pointer_ctx, player.pointer, false) } else { empty };
        let rows = match shot.height {
            Some(_) => ph,
            None => (((used.max.y + PAD) * PPP).ceil() as u32).min(ph),
        };
        let rgb = canvas.draw(gpu, [&mut renderer, &mut pointer_renderer], [&mut ctx, &mut pointer_ctx], [&out_frame, &pout], rows);
        write_ppm(&out.join("img").join(format!("{}.ppm", shot.name)), pw, rows, &rgb);
        println!("picture {} ({pw}x{rows})", shot.name);
    }
    used.max.y
}

// ---------------------------------------------------------------------------------------------
// The code shown on the site
// ---------------------------------------------------------------------------------------------

/// `line` without `t.at(name, ...)` wrappers: what's inside them stays.
fn unwrap_targets(line: &str) -> String {
    let mut s = line.to_string();
    while let Some(start) = s.find("t.at(") {
        let bytes = s.as_bytes();
        // The name argument ends at the first comma outside brackets
        let mut depth = 0;
        let mut comma = None;
        let mut end = None;
        for (i, &b) in bytes.iter().enumerate().skip(start + 5) {
            match b {
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' if depth > 0 => depth -= 1,
                b')' if depth == 0 => {
                    end = Some(i);
                    break;
                }
                b',' if depth == 0 && comma.is_none() => comma = Some(i),
                _ => {}
            }
        }
        let (Some(comma), Some(end)) = (comma, end) else { panic!("can't read t.at(...) in: {line}") };
        let inner = s[comma + 1..end].trim().to_string();
        s = format!("{}{}{}", &s[..start], inner, &s[end + 1..]);
    }
    s
}

/// Writes every `docs:start` section of this file to `code/<name>.rs`, and hello.rs whole.
fn write_code(out: &Path) {
    let source = include_str!("docs.rs");
    let mut current: Option<(String, Vec<String>)> = None;
    for line in source.lines() {
        let trimmed = line.trim();
        if let Some(name) = trimmed.strip_prefix("// docs:start ") {
            current = Some((name.to_string(), Vec::new()));
        } else if trimmed == "// docs:end" {
            let (name, lines) = current.take().expect("docs:end without docs:start");
            let indent = lines.iter().filter(|l| !l.trim().is_empty()).map(|l| l.len() - l.trim_start().len()).min().unwrap_or(0);
            let text: Vec<&str> = lines.iter().map(|l| if l.len() >= indent { &l[indent..] } else { l.trim() }).collect();
            std::fs::write(out.join("code").join(format!("{name}.rs")), text.join("\n") + "\n").unwrap();
        } else if let Some((_, lines)) = &mut current {
            if !line.contains("// docs:hide") {
                lines.push(unwrap_targets(line));
            }
        }
    }
    std::fs::write(out.join("code").join("hello.rs"), include_str!("hello.rs")).unwrap();
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let out = PathBuf::from(args.first().cloned().unwrap_or_else(|| "docs-out".into()));
    let only: Vec<&String> = args.iter().skip(1).collect();
    for dir in ["img", "video", "code"] {
        std::fs::create_dir_all(out.join(dir)).unwrap();
    }
    write_code(&out);
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())).unwrap();
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).unwrap();
    let gpu = Gpu { device, queue };
    let logo = logo_texture(&gpu);
    for shot in shots() {
        if only.is_empty() || only.iter().any(|n| *n == shot.name) {
            run(&gpu, &logo, &shot, &out);
        }
    }
}
