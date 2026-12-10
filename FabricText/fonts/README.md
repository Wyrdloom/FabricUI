# Bundled fonts

- `NotoSans-Regular.ttf`: Noto Sans Regular (Copyright 2022 The Noto Project Authors), licensed under the SIL Open Font License,
  Version 1.1 (stated in the font's own license field; full text in `OFL-1.1.txt`). It is
  FabricUI's default font and is embedded in the library.
- `NotoSansMono-Regular.ttf` and `NotoSansMono-Bold.ttf`: Noto Sans Mono Regular and Bold (Copyright 2022 The Noto Project
  Authors), under the same licence (`OFL-1.1.txt`), embedded only with the `mono` feature (`MONO_FONTS`, `FontId::MONO`).
  Each is a subset of the whole font (about 600 KB a face; about 42 KB each subset), made from Noto Sans Mono 2.014
  (the hinted TTFs of notofonts/latin-greek-cyrillic) with fontTools' `pyftsubset`, keeping:

  | Characters | Range |
  |---|---|
  | Basic Latin | U+0020-007E |
  | Latin-1 Supplement, Latin Extended-A | U+00A0-017F |
  | Dashes, quotes, bullets, the ellipsis; per mille, primes, angle quotes | U+2010-2027, U+2030-203A |
  | The euro and trade mark signs | U+20AC, U+2122 |
  | Arrows left, up, right, down and both ways | U+2190-2195 |
  | Box drawing, blocks and geometric shapes | U+2500-25FF |
  | The replacement character | U+FFFD |

  with its hinting dropped (Fabric Text draws outlines unhinted) and every name kept (the licence fields among them).
  Made again with, for each face (`Regular`, `Bold`):

  ```
  pyftsubset NotoSansMono-Regular.ttf --unicodes="U+0020-007E,U+00A0-017F,U+2010-2027,U+2030-203A,U+20AC,U+2122,U+2190-2199,U+21B5,U+2500-25FF,U+2713-2718,U+FFFD" --no-hinting --name-IDs='*' --notdef-outline --output-file=NotoSansMono-Regular.ttf
  ```

  (The diagonal arrows U+2196-2199, the return arrow U+21B5 and the check marks and crosses U+2713-2718 are asked for, but
  the font has none of them; nor the soft hyphen U+00AD, which is drawn as nothing.) The OFL allows a modified version under its
  name, as Noto declares no Reserved Font Name.
