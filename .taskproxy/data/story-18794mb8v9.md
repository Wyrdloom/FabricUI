---
id: "18794mb8v9"
type: "story"
name: "The terminal and code editor have no monospaced font of their own"
tags:
  - "problem:the-terminal-and-code-editor-have-no-monospaced-font-of-their-own"
order: "p5"
created: "2026-12-10T18:27:53Z"
updated: "2026-12-10T18:27:53Z"
problem: "p5c2q6e0sy"
solutions: ["td21djwt8k"]
tasks: ["4103mlbij5", "rg5hud4d6f"]
---

## Problem

### Summary

The terminal grid and code editor need the app to give them a font; bold is drawn twice and italic stays upright.

### Who

Apps using the terminal or code editor without a monospaced font of their own.

## Implemented

### Bundle a subset of Noto Sans Mono behind a feature

#### Summary

The terminal grid and code editor take a font from the app. Noto Sans Mono would be about 600 KB whole: a subset behind a feature (as Noto Sans is bundled) would let them work with nothing added. The code editor's bold is drawn twice a pixel apart and its italic upright until a font has those faces.

## Built

- `fabric_text`'s `mono` feature: Noto Sans Mono's Regular and Bold, each a subset (about 42 KB; Latin, punctuation, the four arrows, box drawing, blocks and shapes), loaded by `Fonts::new` as `FontId::MONO`. The OFL is beside them, and `FabricText/fonts/README.md` lists what was kept and the `pyftsubset` command (the Development page has it as a Run step, which makes the same bytes).
- `fabric_ui`'s `mono-font` feature makes it every theme's `code_font`: terminals, code editors and inline code are monospaced with nothing added.
- A terminal's bold and italic cells are laid out at that weight and slant: the font's own bold, or thickened and slanted where a font has no such face, each glyph drawn once (no longer twice a pixel apart, nor italic upright). Noto Sans Mono has no italic: it's slanted.

## To check

- `cargo run -p fabric_ui --example demo --features mono-font`: the terminal and code editor in Noto Sans Mono, the terminal's bold line in its real bold.
- Turning `mono-font` on in Task Proxy, if it should stop adding a monospaced font of its own.

#### Tasks

- **Subset Noto Sans Mono's Regular and Bold, saying how** (Done): `FabricText/fonts/NotoSansMono-Regular.ttf` and `-Bold.ttf`: about 42 KB each (600 KB whole), Latin, punctuation, the four arrows, box drawing, blocks and shapes, unhinted, under the OFL beside them. `fonts/README.md` lists what's kept and the `pyftsubset` command; the Development page has a Run step making them again (checked to make the same bytes), and a test checks the subset has what the README lists.
- **Load it as the code font, and draw terminal bold and italic in the font's faces** (Done): `fabric_text`'s `mono` feature loads both faces as `FontId::MONO` (`MONO_FONTS`); `fabric_ui`'s `mono-font` makes it every theme's `code_font`, so terminals, code editors and inline code are monospaced with nothing added. Terminal cells in bold or italic are laid out at that weight and slant: the family's own bold face, or thickened and slanted by the fonts, each glyph once (they were drawn twice a pixel apart, and italic upright). Terminal and editor tests measure in the theme's code font.
