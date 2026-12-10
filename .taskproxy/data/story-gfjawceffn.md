---
id: "gfjawceffn"
type: "story"
name: "Some of Task Proxy's theme effects are missing"
tags:
  - "problem:some-of-task-proxy-s-theme-effects-are-missing"
order: "h7"
created: "2026-12-10T18:27:27Z"
updated: "2026-12-10T18:27:27Z"
problem: "rkznt5swy7"
solutions: ["zq1303f5y9"]
tasks: ["9t44pj0tsg", "x8ik28d69e", "p3gvy4ayyu", "1r0uzcwyom", "h4rwgqj2bz"]
---

## Problem

### Summary

Themes brought over from Task Proxy lack its glows, confetti, the glass look's blur, the angled look's gradient and capitals' letter spacing.

### Who

Task Proxy users who pick those themes.

## Implemented

### Draw glows, confetti, blur, gradients and heading letter spacing

#### Summary

- Task Proxy's glows (soft lights behind the page), confetti in four colours, the glass look's blur, the angled look's gradient fill, and letter spacing for headings drawn in capitals.

## Built

- Glows: `Theme::glows` and `glow_colors`, drawn by `Ui::paint_background` over the texture with a new `GLOW` quad kind (`Painter::glow`); the theme table now carries each theme's glows.
- Confetti in the palette's four colours (`Theme::texture_colors`), each piece in one.
- Glass segments that are see-through show the page under them blurred (`GLASS_BLUR`, as `backdrop-filter: blur(6px)`), with `Painter::texture_pattern_blurred`.
- The angled look's gradient (`Theme::group_gradient`, `GRADIENT` quads, `Painter::gradient_box`), its text readable on both ends.
- Headings and panel titles in capitals spaced out (`Theme::heading_spacing`, `SpanStyle::letter_spacing`, `RichSpan::letter_spacing`).
- The shader and the software renderer draw the new kinds alike; a unit test checks the shader is valid WGSL with no GPU.

## To check

- Run the demo with `--features themes,system-fonts` and go through Neon, Nocturne, Daylight (glows), Confetti (four colours), a glass theme in Task Proxy (page segments soft over the texture), Prism, Cyber or Comet (angled gradient), and Neon, Charcoal, Storm or Lunar (spaced capitals).
- `Quad::_pad` is now `Quad::extra` (a gradient's end colour): an app building quads by hand with `_pad` must rename it.

#### Tasks

- **Draw the theme's glows behind the page** (Done): `Ui::paint_background` draws `Theme::glows` (`Glows::Top`, `Bottom`, `Both`, from Task Proxy's table: `tools/themes/generate.mjs` now writes them) over the texture: soft lights in `glow_colors` from beyond the top right (1000 by 560, 88% -8%, fading out at 62%) and the bottom left (900 by 520, -10% 108%, at 60%), as Task Proxy's `radial-gradient`s were. A new quad kind, `GLOW` (`Painter::glow`), in the shader and the software renderer.
- **Draw confetti in four colours** (Done): Confetti's pieces are each drawn in one of `Theme::texture_colors` (the palette's primary, tertiary, active and button, at the texture's strength): four `TEXTURE` quads, each drawing its share of the pieces (`uv[2]` of `uv[3]`), every piece in exactly one.
- **Show the page blurred under see-through glass segments** (Done): A glass segment (`Ui::segment`, see-through at 82%) shows the page under it blurred, as Task Proxy's `backdrop-filter: blur(6px)`: the page's colour, then its texture blurred (`TEXTURE` with `uv[1]` a Gaussian's standard deviation, 24 samples) and its glows, inside the segment's corners, before its fill. Opaque groups and panels draw none of it. Frames reserve up to nine quads for it.
- **Fill angled groups with their gradient** (Done): The angled look's groups and panels are filled from `over(bg, a, 14%)` at the top left to `over(bg, b, 6%)` at the bottom right (`Theme::group_gradient`, Task Proxy's `linear-gradient(135deg, ...)`), with a new `GRADIENT` quad kind: a box with its corners cut, its end colour packed in the quad's `extra` (was `_pad`). Text is kept readable on both ends; `group_bg` is their mix.
- **Space out headings in capitals** (Done): `Theme::heading_spacing` (0.06 em for themes whose headings are in capitals, as Task Proxy's `--heading-spacing`) spaces out headings, panel titles and markdown's display headings, through new `SpanStyle::letter_spacing` (points, after each cluster drawn; what's drawn as nothing gets none) and `RichSpan::letter_spacing` (ems). Screen readers still read them as written.
