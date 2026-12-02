# Fabric UI

An immediate-mode GUI widget library for desktop tools, rendered with wgpu. It has no
dependencies beyond `wgpu`, `fontdue`, `bytemuck` and (optionally) `winit`, so any project can
use it. It started as part of the Fabric Engine (Faryn's), which uses it for the Creator's tool
panels and the game's on-screen text.

Each frame the app describes its UI and reads what happened from the widgets' return values:

```rust
let output = ctx.run(input, panel_rect, |ui| {
    ui.heading("Lights");
    if ui.button("Add light").clicked() {
        lights.push(Light::default());
    }
    ui.slider(&mut strength, 0.0..=10.0, "Strength");
});
renderer.prepare(&device, &queue, &mut ctx.fonts, &output, screen_size_px, ctx.pixels_per_point());
renderer.paint(&mut render_pass, target_size_px);
```

- `Context` holds the theme, fonts and the state widgets keep between frames (focus, scroll
  offsets, open sections).
- `Ui` places widgets (vertical, horizontal, wrapped, columns) and hit-tests them.
- `UiRenderer` draws a frame's `FrameOutput` in one render pass.
- Text uses real fonts from a glyph atlas; Noto Sans is bundled as the default (`fonts/`,
  SIL Open Font License).
- The `winit` feature (on by default) fills `UiInput` from winit window events.

## Using it

```toml
[dependencies]
fabric_ui = { git = "https://github.com/Wyrdloom/FabricUI" }
```

To work on Fabric UI and a project that uses it together, patch the git source with a local
checkout in the project's own `.cargo/config.toml` (leave it out of git: CI fetches the git
source). Paths are relative to the project's repository:

```toml
[patch."https://github.com/Wyrdloom/FabricUI"]
fabric_ui = { path = "../FabricUI" }
```

## Examples

```sh
cargo run --example hello
cargo run --example demo
cargo run --example snapshot
```

`hello` is the smallest complete app. `docs` makes the pictures, videos and code of Fabric UI's
documentation on wyrdloom.com (`PowerShell/CaptureDocs.ps1` runs it and puts them in the website).
