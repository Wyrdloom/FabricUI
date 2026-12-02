# Test fonts

Fonts this crate's tests read, the same on every machine. They're never built into the library.

Subsets of Noto fonts, cut with `pyftsubset` to the few characters the tests use:

- `NotoColorEmoji-test.ttf`: 😀 (U+1F600) from Noto Color Emoji (Copyright 2022 Google Inc.), as CBDT images.
- `NotoNastaliqUrdu-test.ttf`: the letters of "کتاب" from Noto Nastaliq Urdu Regular (Copyright 2022 The Noto Project Authors), with its layout features (cursive joins).
- `NotoSans-test.ttf`: Noto Sans Regular (Copyright 2022 The Noto Project Authors), cut to Basic Latin, Latin-1 letters and a few combining accents, with its layout features (kerning, marks).
- `NotoSansArabic-test.ttf`: the letters of "سلام" from Noto Sans Arabic Regular (Copyright 2022 The Noto Project Authors), with its layout features.

These are licensed under the SIL Open Font License, Version 1.1 (`OFL-1.1.txt`).
