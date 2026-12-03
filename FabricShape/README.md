# fabric_shape

Shapes text with a font's OpenType GSUB and GPOS tables, after normalising it for the font as HarfBuzz does: kerning, ligatures, marks placed on letters, emoji sequences, and with the `arabic` feature Arabic letters in their joined forms.

It's one of the crates [Fabric UI](https://github.com/Wyrdloom/FabricUI) is made of. Fabric UI's docs live in [Task Proxy](https://www.taskproxy.com), as pages in the repository's `.taskproxy/` folder: [Fabric UI](https://github.com/Wyrdloom/FabricUI/blob/main/.taskproxy/pages/bc6f87d7-33ba-4613-b771-f3f6304d7fa9.md) and [Development](https://github.com/Wyrdloom/FabricUI/blob/main/.taskproxy/pages/bc32721a-b7c5-4cd5-9213-903b2d29730b.md), which lists what each crate does.

## License

MIT (`LICENSE-MIT`) or Apache 2.0 (`LICENSE-APACHE`), at your option. The fonts its tests read (`tests/fonts/`) are subsets of Noto fonts, under the SIL Open Font License 1.1.
