# fabric_webp

Decodes WebP images to RGBA, lossy and lossless, with alpha and animation, and no dependencies. Fabric UI uses it for file previews.

It's one of the crates [Fabric UI](https://github.com/Wyrdloom/FabricUI) is made of. Fabric UI's docs live in [Task Proxy](https://www.taskproxy.com), as pages in the repository's `.taskproxy/` folder: [Fabric UI](https://github.com/Wyrdloom/FabricUI/blob/main/.taskproxy/pages/bc6f87d7-33ba-4613-b771-f3f6304d7fa9.md) and [Development](https://github.com/Wyrdloom/FabricUI/blob/main/.taskproxy/pages/bc32721a-b7c5-4cd5-9213-903b2d29730b.md), which lists what each crate does.

## License

MIT (`LICENSE-MIT`) or Apache 2.0 (`LICENSE-APACHE`), at your option.

The VP8 tables in `src/tables.rs` (token and mode probabilities, quantizer steps) are the numbers of [RFC 6386](https://www.rfc-editor.org/rfc/rfc6386), *VP8 Data Format and Decoding Guide*, and the lossless format's distance codes are those of the [WebP lossless specification](https://developers.google.com/speed/webp/docs/webp_lossless_bitstream_specification). The decoding code is this crate's own.
