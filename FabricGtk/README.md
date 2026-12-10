# fabric_gtk

Fabric UI in a GTK 3 window on Linux: frames drawn with wgpu into a drawing area, and GTK's pointer, keys, scrolling and input method (IME) turned into Fabric UI's input. It's for windows where a webview can't be a child of a winit window (Wayland) or gets no keys there (X11), as in Task Proxy's hybrid window. Tab moves through the UI's widgets and, past the first or last, on to the window's other widgets. With the `accesskit` feature, `FabricArea::enable_screen_readers()` gives screen readers (Orca) the UI's accessibility tree over AT-SPI, through AccessKit's Unix adapter. On Windows and macOS it builds with only its input conversion.

It's one of the crates [Fabric UI](https://github.com/Wyrdloom/FabricUI) is made of, and the only one with an outside dependency of its own (`gtk`, behind its default `gtk` feature: without it, only the conversions and input handling are built, as its unit tests are); no other crate depends on it. Fabric UI's docs live in [Task Proxy](https://www.taskproxy.com), as pages in the repository's `.taskproxy/` folder: [Fabric UI](https://github.com/Wyrdloom/FabricUI/blob/main/.taskproxy/pages/bc6f87d7-33ba-4613-b771-f3f6304d7fa9.md) and [Development](https://github.com/Wyrdloom/FabricUI/blob/main/.taskproxy/pages/bc32721a-b7c5-4cd5-9213-903b2d29730b.md), which lists what each crate does.

```sh
cargo run -p fabric_gtk --example window
```

## License

MIT (`LICENSE-MIT`) or Apache 2.0 (`LICENSE-APACHE`), at your option.
