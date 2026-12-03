# Test fonts

Fonts Fabric UI's own tests read, the same on every machine. They're never built into the library, and they're in this crate's package so its tests build from it as they do here.

- `NotoSansCJK-test.otf`: 漢字かな from Noto Sans CJK JP Regular (Copyright 2014-2021 Adobe), cut with `pyftsubset`, a copy of FabricText's, for headings drawn in a font of the theme's stack.

It's licensed under the SIL Open Font License, Version 1.1 (`OFL-1.1.txt`).
