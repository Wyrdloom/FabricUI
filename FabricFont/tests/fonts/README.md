# Test fonts

Fonts this crate's tests read, the same on every machine. They're never built into the library.

Subsets of Noto fonts, cut with `pyftsubset` to the few characters the tests use:

- `NotoColorEmoji-test.ttf`: 😀 (U+1F600) from Noto Color Emoji (Copyright 2022 Google Inc.), as CBDT images.
- `NotoSans-test.ttf`: Noto Sans Regular (Copyright 2022 The Noto Project Authors), cut to Basic Latin, Latin-1 letters and a few combining accents, with its layout features (kerning, marks).
- `NotoSansCJK-test.otf`: 漢字かな from Noto Sans CJK JP Regular, a CID-keyed CFF font.

These are licensed under the SIL Open Font License, Version 1.1 (`OFL-1.1.txt`).

Made by `make_color_fonts.py` (fontTools), for colour formats the Noto fonts don't use, and licensed as this crate is:

- `ColrTest.ttf`: ★ as two COLR v0 layers, a red square under a smaller blue one.
- `SbixTest.ttf`: ★ as an sbix PNG at 32 pixels to the em, a green square.
