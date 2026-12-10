# fabric_text

Fabric UI's text: fonts with fallback (to the system's fonts with `system-fonts`), text laid out into lines of shaped glyphs, and the glyph atlas they're drawn from. Features add right-to-left text, Arabic, colour emoji, and a bundled monospaced font (`mono`: Noto Sans Mono as `FontId::MONO`).

It's one of the crates [Fabric UI](https://github.com/Wyrdloom/FabricUI) is made of. Fabric UI's docs live in [Task Proxy](https://www.taskproxy.com), as pages in the repository's `.taskproxy/` folder: [Fabric UI](https://github.com/Wyrdloom/FabricUI/blob/main/.taskproxy/pages/bc6f87d7-33ba-4613-b771-f3f6304d7fa9.md) and [Development](https://github.com/Wyrdloom/FabricUI/blob/main/.taskproxy/pages/bc32721a-b7c5-4cd5-9213-903b2d29730b.md), which lists what each crate does.

## License

MIT (`LICENSE-MIT`) or Apache 2.0 (`LICENSE-APACHE`), at your option. It bundles Noto Sans, and with the `mono` feature a subset of Noto Sans Mono's Regular and Bold (`fonts/README.md`), under the SIL Open Font License 1.1 (`fonts/OFL-1.1.txt`).
