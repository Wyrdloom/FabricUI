# Fabric UI

An immediate-mode GUI widget library for desktop tools, rendered with wgpu. Its only outside
dependencies are `wgpu`, `bytemuck` and (optionally) `winit`: fonts, text shaping and the rest
are its own crates, so any project can use it. It started as part of the Fabric Engine (Faryn's), which uses it for the Creator's tool
panels and the game's on-screen text.

Fabric UI's docs live in [Task Proxy](https://www.taskproxy.com), as pages in this repository's
`.taskproxy/` folder (each a Markdown file you can read here too):
[Fabric UI](https://github.com/Wyrdloom/FabricUI/blob/main/.taskproxy/pages/bc6f87d7-33ba-4613-b771-f3f6304d7fa9.md),
[Using It](https://github.com/Wyrdloom/FabricUI/blob/main/.taskproxy/pages/027a7cbf-6692-405b-8ce3-9caa56360f3d.md),
[Development](https://github.com/Wyrdloom/FabricUI/blob/main/.taskproxy/pages/bc32721a-b7c5-4cd5-9213-903b2d29730b.md),
[Website Docs](https://github.com/Wyrdloom/FabricUI/blob/main/.taskproxy/pages/539b7437-d9bb-49c1-a0fb-2ae41965eb68.md). Open the repository in Task Proxy to run their steps. Planned work is kept as Task Proxy items in [`.taskproxy/data/`](https://github.com/Wyrdloom/FabricUI/tree/main/.taskproxy/data), shown on its Tasks screen.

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
- Text uses real fonts from a glyph atlas; Noto Sans is bundled as the default, and with
  `mono-font` a subset of Noto Sans Mono for code (`FabricText/fonts/`, SIL Open Font License).
  Text is shaped (kerning, ligatures, marks), and a character Noto Sans lacks comes from another
  font added with `Fonts::add_font`.
- `svg::rasterize` draws an SVG picture in its own colours (gradients, opacity, transforms, clips,
  masks, blur filters, text in Noto Sans), as a browser's `<img>` does; `widgets::Icon` draws an
  SVG's shapes in one colour.
- The `winit` feature (on by default) fills `UiInput` from winit window events.
- Every widget is in an accessibility tree (for screen readers, with the `accesskit` features)
  that `Harness` also finds widgets in, to test a UI headless as a user would use it.
- `OffscreenRenderer` draws frames into an image with wgpu, and `SoftwareRenderer` draws the same
  image on the CPU, for tests that have no GPU (both are `FrameRenderer`s).

## Features

Each app turns on only what it needs; by default text is Latin, Greek and Cyrillic with fonts it
adds itself.

| Feature | Adds |
|---|---|
| `winit` (default) | `UiInput` from winit window events, and files dragged out of the window into other apps (`winit_drag`, on Windows and macOS; `fabric_gtk` does it on Linux) |
| `bidi` | Right-to-left and mixed text (Hebrew, Arabic), in visual order |
| `arabic` | Arabic letters in their joined forms |
| `color-emoji` | Emoji in colour (Noto Color Emoji, Apple Color Emoji, Segoe UI Emoji) |
| `system-fonts` | The system's fonts fill in characters the loaded fonts lack (CJK, symbols, emoji), read the first time one is needed; `Fonts::set_system_fonts(false)` turns them off, and `Fonts::set_system_font_source` reads them from elsewhere (fonts held in memory, `MemoryFontFiles`, for tests) |
| `intl` | All four above |
| `mono-font` | A monospaced font of its own, bundled: a subset of Noto Sans Mono's Regular and Bold (Latin, punctuation, arrows, box drawing and blocks; `FabricText/fonts/README.md`), as `FontId::MONO` and every theme's `code_font`, so terminals, code editors and inline code are monospaced, their bold its own face, with nothing added |
| `png`, `jpeg`, `gif`, `webp` | Decoding that image format (`fabric_ui::images`), each by a crate of our own; `images` is all four |
| `themes` | Task Proxy's 48 themes (`Theme::named`, `themes::ALL`), with their glows, textures (confetti in four colours), segment looks (glass blurring the page under it, angled filled with a gradient) and headings in spaced capitals |
| `accesskit` | The accessibility tree as AccessKit's (`AccessTree::to_accesskit`), and `access_bridge::AccessBridge` for a window's own adapter (`fabric_gtk`'s `accesskit` feature uses it) |
| `accesskit-winit` | Screen readers on a winit window, through AccessKit's adapter (`winit_input::AccessKitWinit`) |

## Crates

Fabric UI is made of crates in this repository, each in its own folder:

| Crate | What it is |
|---|---|
| `fabric_geom` | Points, rectangles and colours |
| `fabric_png` | PNG decoding with its own DEFLATE, for colour emoji |
| `fabric_jpeg` | JPEG decoding: baseline and progressive |
| `fabric_gif` | GIF decoding, with its own LZW and every frame of an animation |
| `fabric_webp` | WebP decoding: lossy, lossless, alpha and animation |
| `fabric_unicode` | Unicode character data, generated from the Unicode Character Database |
| `fabric_font` | Font reading (TrueType, CFF, collections) and glyph rasterizing |
| `fabric_shape` | OpenType GSUB and GPOS shaping |
| `fabric_bidi` | The Unicode Bidirectional Algorithm, checked against Unicode's own test cases |
| `fabric_text` | Fonts with fallback, rich text layout and the glyph atlas |
| `fabric_gtk` | Fabric UI in a GTK window on Linux (depends on `gtk`; no other crate depends on it) |

## Using it

```toml
[dependencies]
fabric_ui = "0.1"
# Or with the features an app needs, such as text in any language:
# fabric_ui = { version = "0.1", features = ["intl"] }
```

To work on Fabric UI and a project that uses it together, patch it with a local checkout in the
project's own `.cargo/config.toml` (leave it out of git: CI uses the published crates). The crates
it's made of come from the checkout too. Paths are relative to the project's repository:

```toml
[patch.crates-io]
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

## License

Every crate here is licensed under either of, at your option:

- the MIT License (`LICENSE-MIT`)
- the Apache License, Version 2.0 (`LICENSE-APACHE`)

Some hold others' work under their own licences as well: `fabric_text` bundles Noto Sans and, with
its `mono` feature, a subset of Noto Sans Mono (SIL Open Font License 1.1,
`FabricText/fonts/OFL-1.1.txt`); `fabric_ui`, `fabric_text`, `fabric_font` and
`fabric_shape` ship test fonts under the same licence (`OFL-1.1.txt` beside them);
`fabric_unicode`'s and `fabric_bidi`'s tables are made from the Unicode Character Database (Unicode
License v3, their `LICENSE-UNICODE`); and `fabric_shape`'s Indic, Khmer, Myanmar and Universal
shapers follow HarfBuzz (MIT-Modern-Variant, `FabricShape/tools/harfbuzz/COPYING`), with tables made
from HarfBuzz's generators, Microsoft's Universal Shaping Engine data (MIT,
`FabricShape/tools/harfbuzz/ms-use/COPYING`) and the Unicode Character Database (its
`LICENSE-UNICODE`).

Unless you say otherwise, any contribution you submit for inclusion in this work, as defined in the
Apache-2.0 license, is dual licensed as above, without any additional terms or conditions.
