# Test fonts

Fonts this crate's tests read, the same on every machine. They're never built into the library.

Subsets of Noto fonts, cut with `pyftsubset` to the few characters the tests use:

- `NotoColorEmoji-test.ttf`: 😀 (U+1F600) from Noto Color Emoji (Copyright 2022 Google Inc.), as CBDT images.
- `NotoSans-Bold-test.ttf` and `NotoSans-Italic-test.ttf`: Noto Sans Bold and Italic (Copyright 2022 The Noto Project Authors) cut to the space and the letters A to Z and a to z, for choosing a family's faces by weight and slant.
- `NotoSans-a-only.ttf`: Noto Sans Regular cut to the letter a alone, for a font that lacks an accent.
- `NotoSansArabic-test.ttf`: the letters of "سلام" from Noto Sans Arabic Regular (Copyright 2022 The Noto Project Authors), with its layout features.
- `NotoSansCJK-test.otf`: 漢字かな from Noto Sans CJK JP Regular, a CID-keyed CFF font.

These are licensed under the SIL Open Font License, Version 1.1 (`OFL-1.1.txt`).
