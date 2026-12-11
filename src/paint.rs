//! What a frame draws: quads in layers, each run of quads with its clip rect and texture.

use crate::context::Id;
use crate::geom::{Color, Rect, Vec2, vec2};
use crate::text::{Decoration, DecorationKind, Galley, PlacedGlyph};
use std::ops::Range;

#[cfg(test)]
thread_local! {
    /// Glyphs and decorations gone through to draw text, on this thread (for tests that drawing
    /// costs what's in view, not the text's length).
    static WALKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Glyphs and decorations gone through to draw text on this thread since last taken.
#[cfg(test)]
pub(crate) fn take_walked() -> usize {
    WALKED.with(|w| w.replace(0))
}

/// The glyphs and decorations of `galley`, drawn at `pos`, that may be inside `clip`: those of
/// the rows in view, found without going through the rest.
fn in_view(galley: &Galley, pos: Vec2, clip: Rect) -> (&[PlacedGlyph], &[Decoration]) {
    let (top, bottom) = (clip.min.y - pos.y, clip.max.y - pos.y);
    let (g, d) = (galley.glyphs_between(top, bottom), galley.decorations_between(top, bottom));
    #[cfg(test)]
    WALKED.with(|w| w.set(w.get() + g.len() + d.len()));
    (g, d)
}

/// A texture quads can sample: `TextureId::FONT` is the glyph atlas; others are registered
/// with the renderer (`UiRenderer::register_texture`).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct TextureId(pub u32);

impl TextureId {
    pub const FONT: TextureId = TextureId(0);
}

/// What a quad draws (see ui.wgsl).
pub mod kind {
    /// A rounded rectangle; with `border` > 0 only its outline that wide.
    pub const SOLID: u32 = 0;
    /// A glyph: the atlas's alpha (uv in atlas pixels) times the colour. A `radius` other than
    /// 0 turns it round its centre by that many radians, clockwise (turned text).
    pub const GLYPH: u32 = 1;
    /// Saturation (x) by value (y) square for hue `color[0]`.
    pub const SV_SQUARE: u32 = 2;
    /// Vertical hue bar.
    pub const HUE_BAR: u32 = 3;
    /// A texture (uv 0..1) times the colour.
    pub const IMAGE: u32 = 4;
    /// A checkerboard behind see-through colour swatches.
    pub const CHECKER: u32 = 5;
    /// A filled triangle in the quad: pointing right when `uv[0]` is 0, down when 1.
    pub const TRIANGLE: u32 = 6;
    /// A solid four-cornered shape (`Painter::corners`): its corners in `rect` (the first two)
    /// and `uv` (the last two), round in order.
    pub const CORNERS: u32 = 7;
    /// A colour glyph (an emoji): the atlas's colours (uv in atlas pixels), with the colour's
    /// alpha. Turned by `radius` as `GLYPH` is.
    pub const COLOR_GLYPH: u32 = 8;
    /// A rectangle with a radius for each corner, in `uv` (top left, top right, bottom right,
    /// bottom left); a negative one cuts the corner off straight instead. With `border` > 0
    /// only its outline that wide.
    pub const BOX: u32 = 9;
    /// A `BOX`'s outline, `border` wide, in dashes.
    pub const DASHED_BOX: u32 = 10;
    /// A soft shadow: a rounded rectangle (`radius`) inset by `border` in the quad, fading out
    /// over `border` each way across its edge.
    pub const SHADOW: u32 = 11;
    /// A pattern (`uv[0]`: a `Texture`'s index) in the colour, tiled across the window, inside
    /// a rounded rectangle (`radius`). Blurred over `uv[1]` points (a Gaussian's standard
    /// deviation, as CSS's `blur()`; 0 sharp). With `uv[3]` > 0, only the pieces of a pattern
    /// of pieces in several colours (confetti) whose colour is number `uv[2]` of `uv[3]`.
    pub const TEXTURE: u32 = 12;
    /// A `BOX` (its radii in `uv`) filled with a linear gradient from the colour to `extra`'s
    /// (`pack_rgba8`), at `radius` degrees as CSS's `linear-gradient` turns (0 up, 90 right, 135
    /// toward the bottom right), blended as CSS blends gradients.
    pub const GRADIENT: u32 = 13;
    /// A soft light (CSS's `radial-gradient` of a colour fading to transparent): the colour at
    /// `uv[0..2]` (in points across the window), fading to nothing at the ellipse of radii
    /// `uv[2..4]` round it; drawn inside the quad's rounded rectangle (`radius`).
    pub const GLOW: u32 = 14;
}

/// A colour as four bytes (`Quad::extra`): red in the lowest, alpha in the highest, each its
/// value (0 to 1) times 255, rounded.
pub fn pack_rgba8(c: Color) -> u32 {
    let b = c.0.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u32);
    b[0] | b[1] << 8 | b[2] << 16 | b[3] << 24
}

/// The colour `pack_rgba8` packed.
pub fn unpack_rgba8(v: u32) -> Color {
    Color([0, 8, 16, 24].map(|s| ((v >> s) & 0xff) as f32 / 255.0))
}

/// `packed`'s alpha times `opacity`.
fn fade_packed(packed: u32, opacity: f32) -> u32 {
    let a = ((packed >> 24) as f32 * opacity).round() as u32;
    (packed & 0x00ff_ffff) | a.min(255) << 24
}

/// One quad for the renderer. Positions are in UI points.
#[repr(C)]
#[derive(Copy, Clone, Debug, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Quad {
    /// x0, y0, x1, y1
    pub rect: [f32; 4],
    pub uv: [f32; 4],
    pub color: [f32; 4],
    pub radius: f32,
    pub border: f32,
    pub kind: u32,
    /// A second value some kinds read: a `GRADIENT`'s end colour (`pack_rgba8`). 0 otherwise.
    pub extra: u32,
}

/// A run of quads drawn with one clip rect and texture.
#[derive(Clone, Debug, PartialEq)]
pub struct DrawCmd {
    /// In UI points; the renderer turns it into a scissor rect.
    pub clip: Rect,
    pub texture: TextureId,
    pub quads: Range<u32>,
}

/// One popup (a menu, a dropdown's list, a tooltip, a dialog) drawn on its own, for an app that
/// shows popups in a surface of their own (`Context::set_separate_popups`): a child window or a
/// layer over a webview that covers the main surface. Its quads and clip rects are relative to
/// `rect`'s top left, so it's drawn into a surface `rect.size()` big placed at `rect.min`.
#[derive(Clone, Debug)]
pub struct PopupOutput {
    pub id: Id,
    /// Where the popup goes, in the frame's points.
    pub rect: Rect,
    pub quads: Vec<Quad>,
    pub cmds: Vec<DrawCmd>,
    /// The images loaded with `Context::load_image` (as `FrameOutput::images`), for a renderer
    /// drawing it on its own.
    pub images: crate::context::LoadedImages,
}

/// Drawing order: everything in `Background`, then `Popup` on top, then `Tooltip`.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum LayerId {
    #[default]
    Background,
    Popup,
    Tooltip,
}

#[derive(Default)]
pub(crate) struct Layer {
    quads: Vec<Quad>,
    cmds: Vec<DrawCmd>,
}

impl Layer {
    /// What's been drawn since `mark`, each quad with its clip rect, onto `out`: only the font
    /// texture's quads (an image's texture may be gone by the time they're drawn again).
    fn drawn_from(&self, mark: usize, out: &mut Vec<(Rect, Quad)>) {
        for c in self.cmds.iter().filter(|c| c.texture == TextureId::FONT && c.quads.end as usize > mark) {
            let from = (c.quads.start as usize).max(mark);
            out.extend(self.quads[from..c.quads.end as usize].iter().map(|q| (c.clip, *q)));
        }
    }

    /// Fades what's been drawn since `mark` to `opacity` (0 to 1), and scales it by `scale`
    /// about `centre` then moves it by `shift`, clip rects included, as a web page's `opacity`
    /// and `transform` do.
    fn transform(&mut self, mark: usize, centre: Vec2, opacity: f32, scale: f32, shift: Vec2) {
        if mark >= self.quads.len() {
            return;
        }
        let opacity = if opacity.is_nan() { 1.0 } else { opacity.clamp(0.0, 1.0) };
        let scale = if scale.is_finite() { scale } else { 1.0 };
        let shift = if shift.x.is_finite() && shift.y.is_finite() { shift } else { Vec2::ZERO };
        let m = mark as u32;
        let moves = scale != 1.0 || shift != Vec2::ZERO;
        if moves {
            // (A run crossing the mark becomes two, so only the part after it changes)
            if let Some(i) = self.cmds.iter().position(|c| c.quads.start < m && m < c.quads.end) {
                let after = DrawCmd { clip: self.cmds[i].clip, texture: self.cmds[i].texture, quads: m..self.cmds[i].quads.end };
                self.cmds[i].quads.end = m;
                self.cmds.insert(i + 1, after);
            }
        }
        let at = |x: f32, c: f32, d: f32| c + (x - c) * scale + d;
        let point = |r: [f32; 4]| [at(r[0], centre.x, shift.x), at(r[1], centre.y, shift.y), at(r[2], centre.x, shift.x), at(r[3], centre.y, shift.y)];
        if moves {
            for c in self.cmds.iter_mut().filter(|c| c.quads.start >= m) {
                // (Clip rects as wide as everything stay so)
                if c.clip == Rect::EVERYTHING {
                    continue;
                }
                let [x0, y0, x1, y1] = point([c.clip.min.x, c.clip.min.y, c.clip.max.x, c.clip.max.y]);
                c.clip = Rect::from_min_max(vec2(x0, y0), vec2(x1, y1));
            }
        }
        for q in &mut self.quads[mark..] {
            if moves {
                q.rect = point(q.rect);
                match q.kind {
                    kind::CORNERS => q.uv = point(q.uv),
                    kind::BOX | kind::DASHED_BOX | kind::GRADIENT => q.uv = q.uv.map(|r| r * scale),
                    kind::GLOW => {
                        let [x, y, _, _] = point([q.uv[0], q.uv[1], q.uv[0], q.uv[1]]);
                        q.uv = [x, y, q.uv[2] * scale, q.uv[3] * scale];
                    }
                    _ => {}
                }
                // (A glyph's radius is how far it's turned, and a gradient's its angle, not a size)
                if q.kind != kind::GLYPH && q.kind != kind::COLOR_GLYPH && q.kind != kind::GRADIENT {
                    q.radius *= scale;
                    q.border *= scale;
                }
            }
            // (The colour pickers' quads carry a hue in their colour and draw opaque)
            if q.kind != kind::SV_SQUARE && q.kind != kind::HUE_BAR {
                q.color[3] *= opacity;
            }
            // (A gradient's end colour fades with its start)
            if q.kind == kind::GRADIENT {
                q.extra = fade_packed(q.extra, opacity);
            }
        }
    }

    fn push(&mut self, clip: Rect, texture: TextureId, q: Quad) {
        // Quads wholly outside the clip are dropped; partly visible ones are scissored
        let r = if (q.kind == kind::GLYPH || q.kind == kind::COLOR_GLYPH) && q.radius != 0.0 {
            // (A turned glyph reaches as far as its corners do from its centre)
            let r = Rect::from_min_max(crate::geom::vec2(q.rect[0], q.rect[1]), crate::geom::vec2(q.rect[2], q.rect[3]));
            r.expand(r.size().length() * 0.5 - r.width().min(r.height()) * 0.5)
        } else if q.kind == kind::CORNERS {
            // (Its four corners' bounds: two in rect, two in uv)
            let xs = [q.rect[0], q.rect[2], q.uv[0], q.uv[2]];
            let ys = [q.rect[1], q.rect[3], q.uv[1], q.uv[3]];
            let lo = crate::geom::vec2(xs.iter().cloned().fold(f32::MAX, f32::min), ys.iter().cloned().fold(f32::MAX, f32::min));
            let hi = crate::geom::vec2(xs.iter().cloned().fold(f32::MIN, f32::max), ys.iter().cloned().fold(f32::MIN, f32::max));
            Rect::from_min_max(lo, hi)
        } else {
            Rect::from_min_max(crate::geom::vec2(q.rect[0], q.rect[1]), crate::geom::vec2(q.rect[2], q.rect[3]))
        };
        if !r.intersect(&clip).is_positive() {
            return;
        }
        let i = self.quads.len() as u32;
        self.quads.push(q);
        if let Some(c) = self.cmds.last_mut()
            && c.clip == clip && c.texture == texture && c.quads.end == i {
                c.quads.end = i + 1;
                return;
            }
        self.cmds.push(DrawCmd { clip, texture, quads: i..i + 1 });
    }
}

/// The colours of a span of rich text (see `Painter::rich_text`): its text, underline and
/// strikethrough, and the box behind it when it has one (inline code).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct SpanColors {
    pub text: Color,
    pub background: Color,
}

/// A popup's own drawing: what's drawn in the `Popup` and `Tooltip` layers while it's open
/// (`Painter::begin_area`), kept apart so a popup opened inside another (a submenu) is drawn
/// above all of it, and so it can be given to the app on its own.
struct Area {
    id: Id,
    rect: Rect,
    tooltip: bool,
    /// The focus scope of the UI it was opened from (`set_area_scope`).
    scope: Option<Id>,
    /// Over an open modal dialog, and drawn over every other popup (toasts).
    top: bool,
    /// Behind the open modal dialog (`rank_areas`): drawn under it.
    behind: bool,
    layer: Layer,
}

impl Area {
    /// Where it's drawn, bottom to top (with its index after): popups behind the modal dialog,
    /// other popups, those on top, then tooltips.
    fn order(&self) -> (u8, bool) {
        if self.behind { (0, false) } else { (1 + self.tooltip as u8, self.top) }
    }
}

/// Collects a frame's drawing.
#[derive(Default)]
pub struct Painter {
    pub(crate) layers: [Layer; 3],
    areas: Vec<Area>,
    /// The areas being drawn, innermost last.
    stack: Vec<usize>,
    /// Screen pixels per point (the context's), which text is placed on whole pixels of: 0 is 1.
    pub(crate) ppp: f32,
}

/// `pos` moved to the nearest whole screen pixel at `ppp` pixels per point (not a sensible
/// number: 1). Text is placed with this once, at its top-left: its glyphs are whole pixels from
/// there, so every glyph lands on the screen's pixels as it was rasterized. Placed between
/// pixels, each glyph's edge rows are sampled half, and which pixel rows they cover is decided
/// glyph by glyph by rounding error, so letters of a line seem to jump a pixel (2026-12-06).
pub(crate) fn snap_to_pixels(pos: Vec2, ppp: f32) -> Vec2 {
    let s = if ppp.is_finite() && ppp > 0.0 { ppp } else { 1.0 };
    crate::geom::vec2((pos.x * s).round() / s, (pos.y * s).round() / s)
}

fn layer_index(l: LayerId) -> usize {
    match l {
        LayerId::Background => 0,
        LayerId::Popup => 1,
        LayerId::Tooltip => 2,
    }
}

impl Painter {
    /// Where drawing in `layer` goes: the innermost open area's own layer for the popup and
    /// tooltip layers, the shared layer otherwise.
    fn target(&mut self, layer: LayerId) -> &mut Layer {
        match self.stack.last() {
            Some(&i) if layer != LayerId::Background => &mut self.areas[i].layer,
            _ => &mut self.layers[layer_index(layer)],
        }
    }

    /// How many quads drawing in `layer` holds now (where it goes: see `target`): a mark for
    /// `fade_target_since`.
    pub(crate) fn target_len(&mut self, layer: LayerId) -> usize {
        self.target(layer).quads.len()
    }

    /// Draws what's been drawn in `layer` since `mark` (where it goes now: see `target`) at
    /// `opacity` (0 to 1) of its own, as a web page's `opacity`.
    pub(crate) fn fade_target_since(&mut self, layer: LayerId, mark: usize, opacity: f32) {
        let opacity = if opacity.is_nan() { 1.0 } else { opacity.clamp(0.0, 1.0) };
        for q in self.target(layer).quads.iter_mut().skip(mark) {
            // (The colour pickers' quads carry a hue in their colour and draw opaque)
            if q.kind != kind::SV_SQUARE && q.kind != kind::HUE_BAR {
                q.color[3] *= opacity;
            }
            // (A gradient's end colour fades with its start)
            if q.kind == kind::GRADIENT {
                q.extra = fade_packed(q.extra, opacity);
            }
        }
    }

    /// Draws what's been drawn in `layer` since `mark` (where it goes now: see `target`) at
    /// `opacity`, scaled by `scale` about `centre` and moved by `shift` (`Layer::transform`).
    pub(crate) fn transform_target_since(&mut self, layer: LayerId, mark: usize, centre: Vec2, opacity: f32, scale: f32, shift: Vec2) {
        self.target(layer).transform(mark, centre, opacity, scale, shift);
    }

    pub fn quad(&mut self, layer: LayerId, clip: Rect, texture: TextureId, q: Quad) {
        self.target(layer).push(clip, texture, q);
    }

    /// Starts popup `id`'s own drawing: what's drawn in the popup and tooltip layers until
    /// `end_area` is its. A tooltip's area is drawn above every other. Returns its index.
    pub(crate) fn begin_area(&mut self, id: Id, tooltip: bool) -> usize {
        let i = self.areas.len();
        self.areas.push(Area { id, rect: Rect::NOTHING, tooltip, scope: None, top: false, behind: false, layer: Layer::default() });
        self.stack.push(i);
        i
    }

    /// Ends the area `begin_area` started, placed at `rect`.
    pub(crate) fn end_area(&mut self, index: usize, rect: Rect) {
        if let Some(a) = self.areas.get_mut(index) {
            a.rect = rect;
        }
        if let Some(p) = self.stack.iter().rposition(|&i| i == index) {
            self.stack.truncate(p);
        }
    }

    /// Records the focus scope of the UI area `index` is opened from (whether it's in the open
    /// modal dialog, `rank_areas`).
    pub(crate) fn set_area_scope(&mut self, index: usize, scope: Option<Id>) {
        if let Some(a) = self.areas.get_mut(index) {
            a.scope = scope;
        }
    }

    /// Puts area `index` over every other popup, an open modal dialog included (toasts).
    pub(crate) fn set_area_top(&mut self, index: usize) {
        if let Some(a) = self.areas.get_mut(index) {
            a.top = true;
        }
    }

    /// Whether what's drawn now is in an area put on top (`set_area_top`).
    pub(crate) fn in_top_area(&self) -> bool {
        self.stack.iter().any(|&i| self.areas[i].top)
    }

    /// Once the frame's popups are drawn: those `behind` says are behind the open modal dialog
    /// (given each one's id and scope; never one on top) are drawn under it, wherever they were
    /// drawn in the frame.
    pub(crate) fn rank_areas(&mut self, behind: impl Fn(Id, Option<Id>) -> bool) {
        for a in &mut self.areas {
            a.behind = !a.top && behind(a.id, a.scope);
        }
    }

    /// The innermost area being drawn: its index and id.
    pub(crate) fn current_area(&self) -> Option<(usize, Id)> {
        self.stack.last().map(|&i| (i, self.areas[i].id))
    }

    /// Where popup `id`'s area is in the order the frame draws them, bottom to top (popups'
    /// areas behind the modal dialog, then other popups', then those on top, then tooltips',
    /// each in the order they were opened); None when it has none this frame.
    pub(crate) fn area_rank(&self, id: Id) -> Option<usize> {
        let i = self.areas.iter().position(|a| a.id == id)?;
        let a = &self.areas[i];
        let below = self.areas.iter().enumerate().filter(|(j, b)| (b.order(), *j) < (a.order(), i)).count();
        Some(below)
    }

    /// Runs `f` drawing into area `index` again (None: the shared layers), as when it was open
    /// (the focus ring, drawn once the frame's widgets are done).
    pub(crate) fn in_area(&mut self, index: Option<usize>, f: impl FnOnce(&mut Painter)) {
        let saved = std::mem::take(&mut self.stack);
        if let Some(i) = index.filter(|&i| i < self.areas.len()) {
            self.stack.push(i);
        }
        f(self);
        self.stack = saved;
    }

    /// A solid shape with these four corners, round in order (a rectangle seen in perspective,
    /// say: a sticker on something turning).
    pub fn corners(&mut self, layer: LayerId, clip: Rect, c: [Vec2; 4], color: Color) {
        if color.0[3] <= 0.0 {
            return;
        }
        self.quad(layer, clip, TextureId::FONT, Quad {
            rect: [c[0].x, c[0].y, c[1].x, c[1].y],
            uv: [c[2].x, c[2].y, c[3].x, c[3].y],
            color: color.0,
            kind: kind::CORNERS,
            ..Default::default()
        });
    }

    pub fn rect(&mut self, layer: LayerId, clip: Rect, r: Rect, color: Color, radius: f32) {
        if color.0[3] <= 0.0 {
            return;
        }
        self.quad(layer, clip, TextureId::FONT, Quad {
            rect: [r.min.x, r.min.y, r.max.x, r.max.y],
            color: color.0,
            radius,
            kind: kind::SOLID,
            ..Default::default()
        });
    }

    /// The outline of a rounded rectangle, `width` wide, inside `r`.
    pub fn rect_stroke(&mut self, layer: LayerId, clip: Rect, r: Rect, color: Color, radius: f32, width: f32) {
        if color.0[3] <= 0.0 || width <= 0.0 {
            return;
        }
        self.quad(layer, clip, TextureId::FONT, Quad {
            rect: [r.min.x, r.min.y, r.max.x, r.max.y],
            color: color.0,
            radius,
            border: width,
            kind: kind::SOLID,
            ..Default::default()
        });
    }

    /// Laid-out text with its top-left at `pos` (only what's in `clip` is gone through).
    pub fn text(&mut self, layer: LayerId, clip: Rect, pos: Vec2, galley: &Galley, color: Color) {
        let pos = snap_to_pixels(pos, self.ppp);
        for g in in_view(galley, pos, clip).0 {
            let r = g.rect.translate(pos);
            self.quad(layer, clip, TextureId::FONT, Quad {
                rect: [r.min.x, r.min.y, r.max.x, r.max.y],
                uv: [g.atlas[0] as f32, g.atlas[1] as f32, g.atlas[2] as f32, g.atlas[3] as f32],
                color: if g.color { [1.0, 1.0, 1.0, color.0[3]] } else { color.0 },
                kind: if g.color { kind::COLOR_GLYPH } else { kind::GLYPH },
                ..Default::default()
            });
        }
    }

    /// Laid-out text turned `radians` clockwise round `pos` (its top left), as a table's titles
    /// leaned at 45 degrees: each glyph placed along the turned line and turned with it.
    pub fn text_turned(&mut self, layer: LayerId, clip: Rect, pos: Vec2, galley: &Galley, color: Color, radians: f32) {
        let pos = snap_to_pixels(pos, self.ppp);
        let (sin, cos) = radians.sin_cos();
        for g in &galley.glyphs {
            let c = g.rect.center();
            let at = pos + crate::geom::vec2(c.x * cos - c.y * sin, c.x * sin + c.y * cos);
            let half = g.rect.size() * 0.5;
            self.quad(layer, clip, TextureId::FONT, Quad {
                rect: [at.x - half.x, at.y - half.y, at.x + half.x, at.y + half.y],
                uv: [g.atlas[0] as f32, g.atlas[1] as f32, g.atlas[2] as f32, g.atlas[3] as f32],
                color: if g.color { [1.0, 1.0, 1.0, color.0[3]] } else { color.0 },
                radius: radians,
                kind: if g.color { kind::COLOR_GLYPH } else { kind::GLYPH },
                ..Default::default()
            });
        }
    }

    /// Laid-out text in a colour running from `from` at its left to `to` at its right, glyph by
    /// glyph (a heading drawn in a gradient).
    pub fn text_gradient(&mut self, layer: LayerId, clip: Rect, pos: Vec2, galley: &Galley, from: Color, to: Color) {
        let w = galley.size.x.max(1.0);
        let pos = snap_to_pixels(pos, self.ppp);
        for g in in_view(galley, pos, clip).0 {
            let r = g.rect.translate(pos);
            let color = if g.color { [1.0, 1.0, 1.0, from.0[3]] } else { from.lerp(to, (g.rect.center().x / w).clamp(0.0, 1.0)).0 };
            self.quad(layer, clip, TextureId::FONT, Quad {
                rect: [r.min.x, r.min.y, r.max.x, r.max.y],
                uv: [g.atlas[0] as f32, g.atlas[1] as f32, g.atlas[2] as f32, g.atlas[3] as f32],
                color,
                kind: if g.color { kind::COLOR_GLYPH } else { kind::GLYPH },
                ..Default::default()
            });
        }
    }

    /// A rectangle with a radius for each corner (top left, top right, bottom right, bottom
    /// left; a negative one cuts the corner off straight), filled, or its outline `border` wide
    /// (dashed when `dashed`).
    #[allow(clippy::too_many_arguments)]
    pub fn box_corners(&mut self, layer: LayerId, clip: Rect, r: Rect, color: Color, radii: [f32; 4], border: f32, dashed: bool) {
        if color.0[3] <= 0.0 {
            return;
        }
        self.quad(layer, clip, TextureId::FONT, Quad {
            rect: [r.min.x, r.min.y, r.max.x, r.max.y],
            uv: radii,
            color: color.0,
            border,
            kind: if dashed && border > 0.0 { kind::DASHED_BOX } else { kind::BOX },
            ..Default::default()
        });
    }

    /// A soft shadow of a rounded rectangle `r`, fading out over `blur` across its edge.
    pub fn shadow(&mut self, layer: LayerId, clip: Rect, r: Rect, color: Color, radius: f32, blur: f32) {
        if color.0[3] <= 0.0 {
            return;
        }
        let b = blur.max(0.5);
        let q = r.expand(b);
        self.quad(layer, clip, TextureId::FONT, Quad {
            rect: [q.min.x, q.min.y, q.max.x, q.max.y],
            color: color.0,
            radius,
            border: b,
            kind: kind::SHADOW,
            ..Default::default()
        });
    }

    /// Pattern `pattern` (a `Texture`'s index) in `color` over `r`, rounded by `radius`.
    pub fn texture_pattern(&mut self, layer: LayerId, clip: Rect, r: Rect, pattern: u32, color: Color, radius: f32) {
        self.texture_pattern_blurred(layer, clip, r, pattern, color, radius, 0.0, None);
    }

    /// `texture_pattern` blurred over `blur` points (a Gaussian's standard deviation, as CSS's
    /// `blur()`), and with `piece` as `Some((k, n))`, only the pieces of a pattern drawn in `n`
    /// colours (confetti) that are in colour `k` (0 to `n - 1`): a quad for each colour draws
    /// them all.
    #[allow(clippy::too_many_arguments)]
    pub fn texture_pattern_blurred(&mut self, layer: LayerId, clip: Rect, r: Rect, pattern: u32, color: Color, radius: f32, blur: f32, piece: Option<(u32, u32)>) {
        if color.0[3] <= 0.0 {
            return;
        }
        let (k, n) = piece.map_or((0.0, 0.0), |(k, n)| (k as f32, n as f32));
        self.quad(layer, clip, TextureId::FONT, Quad {
            rect: [r.min.x, r.min.y, r.max.x, r.max.y],
            uv: [pattern as f32, blur.max(0.0), k, n],
            color: color.0,
            radius,
            kind: kind::TEXTURE,
            ..Default::default()
        });
    }

    /// `r` (its corners as `box_corners` takes them) filled with a linear gradient from `from`
    /// to `to`, at `degrees` as CSS's `linear-gradient` turns: 0 runs up, 90 right, 135 from the
    /// top left to the bottom right.
    #[allow(clippy::too_many_arguments)]
    pub fn gradient_box(&mut self, layer: LayerId, clip: Rect, r: Rect, from: Color, to: Color, radii: [f32; 4], degrees: f32) {
        if from.0[3] <= 0.0 && to.0[3] <= 0.0 {
            return;
        }
        self.quad(layer, clip, TextureId::FONT, Quad {
            rect: [r.min.x, r.min.y, r.max.x, r.max.y],
            uv: radii,
            color: from.0,
            radius: degrees,
            kind: kind::GRADIENT,
            extra: pack_rgba8(to),
            ..Default::default()
        });
    }

    /// A soft light over `r` (rounded by `radius`): `color` at `centre`, fading to nothing at
    /// the ellipse of radii `radii` round it, as CSS's `radial-gradient(color, transparent)`.
    #[allow(clippy::too_many_arguments)]
    pub fn glow(&mut self, layer: LayerId, clip: Rect, r: Rect, radius: f32, centre: Vec2, radii: Vec2, color: Color) {
        if color.0[3] <= 0.0 || radii.x <= 0.0 || radii.y <= 0.0 {
            return;
        }
        self.quad(layer, clip, TextureId::FONT, Quad {
            rect: [r.min.x, r.min.y, r.max.x, r.max.y],
            uv: [centre.x, centre.y, radii.x, radii.y],
            color: color.0,
            radius,
            kind: kind::GLOW,
            ..Default::default()
        });
    }

    /// Rich text (`Fonts::layout_spans`) with its top-left at `pos`, each span in its colours
    /// (`colors[span]`; the last for spans past the end): backgrounds first, a little wider than
    /// their text and rounded, then the glyphs, then underlines and strikethroughs.
    pub fn rich_text(&mut self, layer: LayerId, clip: Rect, pos: Vec2, galley: &Galley, colors: &[SpanColors]) {
        let Some(&last) = colors.last() else { return };
        let of = |span: u32| colors.get(span as usize).copied().unwrap_or(last);
        let pos = snap_to_pixels(pos, self.ppp);
        let (glyphs, decorations) = in_view(galley, pos, clip);
        for d in decorations.iter().filter(|d| d.kind == DecorationKind::Background) {
            let r = d.rect.translate(pos);
            let r = Rect::from_min_max(r.min - crate::geom::vec2(2.0, 0.0), r.max + crate::geom::vec2(2.0, 0.0));
            self.rect(layer, clip, r, of(d.span).background, 3.0);
        }
        for g in glyphs {
            let r = g.rect.translate(pos);
            let color = of(g.span).text;
            self.quad(layer, clip, TextureId::FONT, Quad {
                rect: [r.min.x, r.min.y, r.max.x, r.max.y],
                uv: [g.atlas[0] as f32, g.atlas[1] as f32, g.atlas[2] as f32, g.atlas[3] as f32],
                color: if g.color { [1.0, 1.0, 1.0, color.0[3]] } else { color.0 },
                kind: if g.color { kind::COLOR_GLYPH } else { kind::GLYPH },
                ..Default::default()
            });
        }
        for d in decorations.iter().filter(|d| d.kind != DecorationKind::Background) {
            self.rect(layer, clip, d.rect.translate(pos), of(d.span).text, 0.0);
        }
    }

    /// A small filled arrow: pointing right, or down when `down`.
    pub fn triangle(&mut self, layer: LayerId, clip: Rect, r: Rect, color: Color, down: bool) {
        self.triangle_to(layer, clip, r, color, if down { 1 } else { 0 });
    }

    /// A triangle filling `r`, pointing right (0), down (1), left (2) or up (3).
    pub fn triangle_to(&mut self, layer: LayerId, clip: Rect, r: Rect, color: Color, dir: u8) {
        self.quad(layer, clip, TextureId::FONT, Quad {
            rect: [r.min.x, r.min.y, r.max.x, r.max.y],
            uv: [(dir % 4) as f32, 0.0, 0.0, 0.0],
            color: color.0,
            kind: kind::TRIANGLE,
            ..Default::default()
        });
    }

    pub fn image(&mut self, layer: LayerId, clip: Rect, texture: TextureId, r: Rect, uv: Rect, tint: Color) {
        self.quad(layer, clip, texture, Quad {
            rect: [r.min.x, r.min.y, r.max.x, r.max.y],
            uv: [uv.min.x, uv.min.y, uv.max.x, uv.max.y],
            color: tint.0,
            kind: kind::IMAGE,
            ..Default::default()
        });
    }

    /// Reserves a quad to fill in later (a frame drawn behind content whose size isn't known
    /// yet). Returns its index, or None when `clip` is empty.
    pub(crate) fn placeholder(&mut self, layer: LayerId, clip: Rect) -> Option<usize> {
        let l = self.target(layer);
        let before = l.quads.len();
        l.push(clip, TextureId::FONT, Quad { rect: [clip.min.x, clip.min.y, clip.max.x, clip.max.y], ..Default::default() });
        (l.quads.len() > before).then_some(before)
    }

    pub(crate) fn fill_placeholder(&mut self, layer: LayerId, index: Option<usize>, r: Rect, color: Color, radius: f32) {
        if let Some(i) = index {
            self.target(layer).quads[i] = Quad {
                rect: [r.min.x, r.min.y, r.max.x, r.max.y],
                color: color.0,
                radius,
                kind: kind::SOLID,
                ..Default::default()
            };
        }
    }

    /// Puts `q` in a quad reserved by `placeholder` (an empty one, `Quad::default()`, draws
    /// nothing).
    pub(crate) fn fill_placeholder_quad(&mut self, layer: LayerId, index: Option<usize>, q: Quad) {
        if let Some(i) = index {
            self.target(layer).quads[i] = q;
        }
    }

    /// How many quads the background layer holds: a mark for `fade_since`.
    pub(crate) fn background_len(&self) -> usize {
        self.layers[0].quads.len()
    }

    /// What's been drawn in the background layer since `mark`, each quad with its clip rect, put into
    /// `out` (emptied first, so a caller asking every frame keeps one allocation): drawn again later
    /// with `redraw`. Only the font texture's quads (text, shapes, patterns): an image's texture may
    /// be gone by then.
    pub(crate) fn drawn_since_into(&self, mark: usize, out: &mut Vec<(Rect, Quad)>) {
        out.clear();
        self.layers[0].drawn_from(mark, out);
    }

    /// Draws what `drawn_since_into` gave in the background layer again.
    pub(crate) fn redraw(&mut self, drawn: &[(Rect, Quad)]) {
        for (clip, q) in drawn {
            self.layers[0].push(*clip, TextureId::FONT, *q);
        }
    }

    /// Forgets what's been drawn in the background layer since `mark`.
    pub(crate) fn truncate_background(&mut self, mark: usize) {
        let l = &mut self.layers[0];
        let m = mark as u32;
        l.quads.truncate(mark);
        l.cmds.retain(|c| c.quads.start < m);
        if let Some(c) = l.cmds.last_mut() {
            c.quads.end = c.quads.end.min(m);
        }
    }

    /// Fades what's been drawn in the background layer since `mark` to `opacity` (0 to 1), and
    /// scales it by `scale` about `centre`, clip rects included (a page fading in or out as it
    /// changes, as a web page's `opacity` and `transform: scale()` do).
    pub(crate) fn fade_since(&mut self, mark: usize, centre: Vec2, opacity: f32, scale: f32) {
        self.layers[0].transform(mark, centre, opacity, scale, Vec2::ZERO);
    }

    /// Popup area `index`'s id, where it was placed, whether it's a tooltip's, whether it's on
    /// top (`set_area_top`), and the focus scope it was opened from.
    pub(crate) fn area_info(&self, index: usize) -> Option<(Id, Rect, bool, bool, Option<Id>)> {
        self.areas.get(index).map(|a| (a.id, a.rect, a.tooltip, a.top, a.scope))
    }

    /// How many quads popup area `index` holds.
    pub(crate) fn area_len(&self, index: usize) -> usize {
        self.areas.get(index).map_or(0, |a| a.layer.quads.len())
    }

    /// What popup area `index` has drawn, each quad with its clip rect, into `out` (emptied
    /// first): drawn again later with `redraw_area`. Only the font texture's quads, as
    /// `drawn_since_into`.
    pub(crate) fn area_drawn(&self, index: usize, out: &mut Vec<(Rect, Quad)>) {
        out.clear();
        if let Some(a) = self.areas.get(index) {
            a.layer.drawn_from(0, out);
        }
    }

    /// Draws what `area_drawn` gave in popup area `index` again.
    pub(crate) fn redraw_area(&mut self, index: usize, drawn: &[(Rect, Quad)]) {
        if let Some(a) = self.areas.get_mut(index) {
            for (clip, q) in drawn {
                a.layer.push(*clip, TextureId::FONT, *q);
            }
        }
    }

    /// Popup area `index` drawn moving (`crate::widgets::Motion`): all of it at `opacity`, and
    /// what it drew from its `from`th quad on scaled by `scale` about `centre`, then moved by
    /// `shift`, clip rects included (a modal dialog's box growing over a backdrop that only
    /// fades).
    pub(crate) fn transform_area(&mut self, index: usize, from: usize, centre: Vec2, opacity: f32, scale: f32, shift: Vec2) {
        if let Some(a) = self.areas.get_mut(index) {
            a.layer.transform(from, centre, 1.0, scale, shift);
            a.layer.transform(0, centre, opacity, 1.0, Vec2::ZERO);
        }
    }

    #[cfg(test)]
    pub(crate) fn finish(&mut self) -> (Vec<Quad>, Vec<DrawCmd>) {
        let (quads, cmds, _) = self.finish_with(false);
        (quads, cmds)
    }

    /// The frame's drawing, in order: the background, the popup layer, popups' areas (by
    /// `area_rank`), the tooltip layer, tooltips' areas. With `separate`, the areas are left out of it and given
    /// on their own, each relative to its rect.
    pub(crate) fn finish_with(&mut self, separate: bool) -> (Vec<Quad>, Vec<DrawCmd>, Vec<PopupOutput>) {
        fn append(quads: &mut Vec<Quad>, cmds: &mut Vec<DrawCmd>, l: &mut Layer) {
            let base = quads.len() as u32;
            quads.append(&mut l.quads);
            for mut c in l.cmds.drain(..) {
                c.quads = c.quads.start + base..c.quads.end + base;
                cmds.push(c);
            }
        }
        let mut quads = Vec::new();
        let mut cmds = Vec::new();
        let mut popups = Vec::new();
        let mut areas = std::mem::take(&mut self.areas);
        self.stack.clear();
        // (Behind the modal dialog, then other popups', on top, and tooltips', each in the order
        // they were opened)
        areas.sort_by_key(|a| a.order());
        let [bg, popup, tooltip] = &mut self.layers;
        append(&mut quads, &mut cmds, bg);
        append(&mut quads, &mut cmds, popup);
        for tooltips in [false, true] {
            if tooltips {
                append(&mut quads, &mut cmds, tooltip);
            }
            for a in areas.iter_mut().filter(|a| (a.order().0 == 2) == tooltips) {
                if !separate {
                    append(&mut quads, &mut cmds, &mut a.layer);
                } else if a.rect.is_positive() {
                    let d = vec2(-a.rect.min.x, -a.rect.min.y);
                    let mut q = std::mem::take(&mut a.layer.quads);
                    for q in &mut q {
                        q.rect = [q.rect[0] + d.x, q.rect[1] + d.y, q.rect[2] + d.x, q.rect[3] + d.y];
                        if q.kind == kind::CORNERS {
                            q.uv = [q.uv[0] + d.x, q.uv[1] + d.y, q.uv[2] + d.x, q.uv[3] + d.y];
                        }
                    }
                    let c = a.layer.cmds.drain(..).map(|c| DrawCmd { clip: c.clip.translate(d), ..c }).collect();
                    popups.push(PopupOutput { id: a.id, rect: a.rect, quads: q, cmds: c, images: Default::default() });
                }
            }
        }
        (quads, cmds, popups)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::vec2;

    #[test]
    fn a_popup_opened_in_another_is_drawn_above_all_of_it_and_can_come_out_on_its_own() {
        let mut p = Painter::default();
        let all = Rect::EVERYTHING;
        let at = |x: f32| Rect::from_min_size(vec2(x, 10.0), vec2(5.0, 5.0));
        let menu = p.begin_area(Id(1), false);
        p.rect(LayerId::Popup, all, at(1.0), Color::WHITE, 0.0);
        let sub = p.begin_area(Id(2), false);
        p.rect(LayerId::Popup, all, at(2.0), Color::WHITE, 0.0);
        p.end_area(sub, Rect::from_min_size(vec2(2.0, 10.0), vec2(50.0, 50.0)));
        // (The menu's own, drawn after its submenu opened)
        p.rect(LayerId::Popup, all, at(3.0), Color::WHITE, 0.0);
        p.end_area(menu, Rect::from_min_size(vec2(0.0, 0.0), vec2(50.0, 50.0)));
        p.rect(LayerId::Background, all, at(4.0), Color::WHITE, 0.0);
        let (quads, _) = p.finish();
        let xs: Vec<f32> = quads.iter().map(|q| q.rect[0]).collect();
        assert_eq!(xs, [4.0, 1.0, 3.0, 2.0]);
        // Apart: each relative to its own rect, the frame left with the rest
        let menu = p.begin_area(Id(1), false);
        p.rect(LayerId::Popup, all, at(12.0), Color::WHITE, 0.0);
        p.end_area(menu, Rect::from_min_size(vec2(10.0, 10.0), vec2(50.0, 50.0)));
        p.rect(LayerId::Background, all, at(4.0), Color::WHITE, 0.0);
        let (quads, _, popups) = p.finish_with(true);
        assert_eq!(quads.len(), 1);
        assert_eq!(popups.len(), 1);
        assert_eq!((popups[0].id, popups[0].quads[0].rect[0], popups[0].quads[0].rect[1]), (Id(1), 2.0, 0.0));
        assert_eq!(popups[0].cmds[0].quads, 0..1);
    }

    #[test]
    fn popups_behind_a_modal_dialog_are_drawn_under_it_and_toasts_over_it() {
        let mut p = Painter::default();
        let all = Rect::EVERYTHING;
        let at = |x: f32| Rect::from_min_size(vec2(x, 10.0), vec2(5.0, 5.0));
        let place = Rect::from_min_size(vec2(0.0, 0.0), vec2(50.0, 50.0));
        let area = |p: &mut Painter, id: u64, x: f32, tooltip: bool| {
            let a = p.begin_area(Id(id), tooltip);
            p.rect(if tooltip { LayerId::Tooltip } else { LayerId::Popup }, all, at(x), Color::WHITE, 0.0);
            p.end_area(a, place);
        };
        // Toasts first, then the modal dialog, a menu behind it, and a tooltip
        let toasts = p.begin_area(Id(1), false);
        p.set_area_top(toasts);
        p.rect(LayerId::Popup, all, at(1.0), Color::WHITE, 0.0);
        p.end_area(toasts, place);
        area(&mut p, 2, 2.0, false);
        area(&mut p, 3, 3.0, false);
        area(&mut p, 4, 4.0, true);
        p.rank_areas(|id, _| id == Id(3) || id == Id(1));
        let ranks: Vec<_> = (1..=4).map(|i| p.area_rank(Id(i))).collect();
        assert_eq!(ranks, [Some(2), Some(1), Some(0), Some(3)], "the menu, the dialog, toasts, the tooltip");
        let (quads, _) = p.finish();
        let xs: Vec<f32> = quads.iter().map(|q| q.rect[0]).collect();
        assert_eq!(xs, [3.0, 2.0, 1.0, 4.0]);
    }

    #[test]
    fn a_placeholder_in_a_popup_is_filled_in_the_popup() {
        let mut p = Painter::default();
        let all = Rect::EVERYTHING;
        let at = |x: f32| Rect::from_min_size(vec2(x, 10.0), vec2(5.0, 5.0));
        // (Something in the shared popup layer, whose first quad the slot's index also names)
        p.rect(LayerId::Popup, all, at(1.0), Color::WHITE, 0.0);
        let area = p.begin_area(Id(1), false);
        let a = p.placeholder(LayerId::Popup, all);
        let b = p.placeholder(LayerId::Popup, all);
        p.fill_placeholder_quad(LayerId::Popup, a, Quad { rect: [2.0, 10.0, 7.0, 15.0], kind: kind::SOLID, ..Default::default() });
        p.fill_placeholder_quad(LayerId::Popup, b, Quad { rect: [3.0, 10.0, 8.0, 15.0], kind: kind::SOLID, ..Default::default() });
        p.end_area(area, Rect::from_min_size(vec2(0.0, 0.0), vec2(50.0, 50.0)));
        let (quads, _) = p.finish();
        let xs: Vec<f32> = quads.iter().map(|q| q.rect[0]).collect();
        assert_eq!(xs, [1.0, 2.0, 3.0], "the shared layer's quad is left alone");
    }

    #[test]
    fn a_framed_panel_inside_a_popup_draws_its_frame_there() {
        use crate::access::Role;
        use crate::testing::Driver;
        let mut d = Driver::new();
        let ui = |ui: &mut crate::Ui| {
            ui.label("Under");
            let id = ui.make_id("popup");
            ui.popup_area(id, Rect::from_min_size(vec2(10.0, 10.0), vec2(200.0, 200.0)), true, |ui| {
                ui.panel("Inside", |ui| ui.label("Text"));
                ((), Rect::from_min_size(vec2(10.0, 10.0), vec2(200.0, 200.0)))
            });
        };
        d.idle(ui);
        let (_, out) = d.frame(Default::default(), ui);
        assert!(out.access.find(Role::Region, "Inside").is_some());
        d.ctx.set_separate_popups(true);
        let (_, apart) = d.frame(Default::default(), ui);
        let (_, under) = Driver::new().frame(Default::default(), |ui| ui.label("Under"));
        assert_eq!(apart.quads.len(), under.quads.len(), "nothing of the panel is drawn under the popup");
        assert!(!apart.popups[0].quads.is_empty());
    }

    #[test]
    fn text_taller_than_its_clip_is_gone_through_only_where_its_in_view() {
        use crate::text::{FontId, SpanStyle};
        let mut fonts = crate::text::test_fonts();
        fonts.set_system_fonts(false);
        let text = (0..3000).map(|i| format!("row {i} of the text")).collect::<Vec<_>>().join("\n");
        let style = SpanStyle { underline: true, background: true, ..SpanStyle::new(FontId::DEFAULT, 14.0) };
        let g = fonts.layout_spans(&[(&text, style)], None);
        let clip = Rect::from_min_size(vec2(0.0, 0.0), vec2(300.0, 200.0));
        let shows = |r: Rect| r.intersect(&clip).is_positive();
        let colors = [SpanColors { text: Color::WHITE, background: Color::BLACK }];
        for pos in [vec2(5.0, 0.0), vec2(5.0, -20_000.0), vec2(5.0, 150.0 - g.size.y)] {
            let glyphs = g.glyphs.iter().filter(|x| shows(x.rect.translate(pos))).count();
            let lines = g.decorations.iter().filter(|d| d.kind != DecorationKind::Background && shows(d.rect.translate(pos))).count();
            let boxes = g.decorations.iter().filter(|d| d.kind == DecorationKind::Background && shows({ let r = d.rect.translate(pos); Rect::from_min_max(r.min - vec2(2.0, 0.0), r.max + vec2(2.0, 0.0)) })).count();
            assert!(glyphs > 50);
            type Draw<'a> = &'a dyn Fn(&mut Painter);
            let draws: [(Draw, usize); 3] = [
                (&|p| p.text(LayerId::Background, clip, pos, &g, Color::WHITE), glyphs),
                (&|p| p.text_gradient(LayerId::Background, clip, pos, &g, Color::WHITE, Color::BLACK), glyphs),
                (&|p| p.rich_text(LayerId::Background, clip, pos, &g, &colors), glyphs + lines + boxes),
            ];
            for (draw, drawn) in draws {
                let mut p = Painter::default();
                take_walked();
                draw(&mut p);
                let walked = take_walked();
                assert!(walked < 2_000, "{walked} of {} glyphs gone through", g.glyphs.len());
                assert_eq!(p.finish().0.len(), drawn, "every one in view drawn");
            }
        }
    }

    /// What's drawn since a mark is given the same into a buffer kept from before (emptied first) as in a new one.
    #[test]
    fn what_was_drawn_since_a_mark_is_the_same_into_a_kept_buffer() {
        let mut p = Painter::default();
        let clip = Rect::from_min_size(vec2(0.0, 0.0), vec2(100.0, 100.0));
        let at = |x: f32| Rect::from_min_size(vec2(x, 10.0), vec2(5.0, 5.0));
        p.rect(LayerId::Background, clip, at(1.0), Color::WHITE, 0.0);
        let mark = p.background_len();
        p.rect(LayerId::Background, clip, at(2.0), Color::WHITE, 0.0);
        p.rect(LayerId::Background, Rect::EVERYTHING, at(3.0), Color::WHITE, 0.0);
        // (An image's quad is left out of both)
        p.image(LayerId::Background, clip, TextureId(7), at(4.0), at(0.0), Color::WHITE);
        let mut fresh = Vec::new();
        p.drawn_since_into(mark, &mut fresh);
        let mut kept = vec![(clip, Quad::default()); 5];
        p.drawn_since_into(mark, &mut kept);
        let key = |d: &[(Rect, Quad)]| d.iter().map(|(c, q)| (*c, q.rect)).collect::<Vec<_>>();
        assert_eq!(key(&kept), key(&fresh));
        assert_eq!(key(&fresh), vec![(clip, [2.0, 10.0, 7.0, 15.0]), (Rect::EVERYTHING, [3.0, 10.0, 8.0, 15.0])]);
    }

    #[test]
    fn a_colour_packed_in_four_bytes_comes_back_as_it_was() {
        let c = Color::rgba(1.0, 0.2, 0.0, 0.6);
        let back = unpack_rgba8(pack_rgba8(c));
        for k in 0..4 {
            assert!((back.0[k] - c.0[k]).abs() <= 0.5 / 255.0 + 1e-6, "{back:?}");
        }
    }

    /// A gradient fading (a closing popup, a toast going) fades its end with its start: its end colour is in
    /// `extra`, which fading the colour alone left as it was.
    #[test]
    fn fading_a_gradient_fades_both_its_ends() {
        let mut p = Painter::default();
        let r = Rect::from_min_size(vec2(0.0, 0.0), vec2(40.0, 20.0));
        let mark = p.background_len();
        p.gradient_box(LayerId::Background, Rect::EVERYTHING, r, Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0), [0.0; 4], 135.0);
        p.fade_since(mark, r.center(), 0.5, 1.0);
        let (quads, _) = p.finish();
        assert_eq!(quads[0].color[3], 0.5);
        assert_eq!(unpack_rgba8(quads[0].extra), Color::rgba(0.0, 0.0, 1.0, 128.0 / 255.0));
    }

    /// A glow moved and scaled with what's drawn (a dialog opening) keeps its centre and reach in step with it.
    #[test]
    fn a_glow_moves_and_scales_with_what_it_is_drawn_in() {
        let mut p = Painter::default();
        let r = Rect::from_min_size(vec2(0.0, 0.0), vec2(100.0, 100.0));
        let mark = p.background_len();
        p.glow(LayerId::Background, Rect::EVERYTHING, r, 0.0, vec2(100.0, 0.0), vec2(60.0, 30.0), Color::WHITE.alpha(0.2));
        p.fade_since(mark, vec2(0.0, 0.0), 1.0, 0.5);
        let (quads, _) = p.finish();
        assert_eq!(quads[0].uv, [50.0, 0.0, 30.0, 15.0]);
    }

    #[test]
    fn runs_merge_and_layers_order() {
        let mut p = Painter::default();
        let clip = Rect::from_min_size(vec2(0.0, 0.0), vec2(100.0, 100.0));
        let r = Rect::from_min_size(vec2(1.0, 1.0), vec2(5.0, 5.0));
        p.rect(LayerId::Popup, clip, r, Color::WHITE, 0.0);
        p.rect(LayerId::Background, clip, r, Color::WHITE, 0.0);
        p.rect(LayerId::Background, clip, r, Color::WHITE, 0.0);
        // Outside the clip: dropped
        p.rect(LayerId::Background, clip, r.translate(vec2(500.0, 0.0)), Color::WHITE, 0.0);
        let (quads, cmds) = p.finish();
        assert_eq!(quads.len(), 3);
        assert_eq!(cmds, vec![
            DrawCmd { clip, texture: TextureId::FONT, quads: 0..2 },
            DrawCmd { clip, texture: TextureId::FONT, quads: 2..3 },
        ]);
    }

    #[test]
    fn turned_text_places_each_glyph_along_the_turned_line_and_turns_it() {
        let angle = std::f32::consts::FRAC_PI_4;
        let mut level = Vec::new();
        let mut h = crate::Harness::new(|ui| {
            let g = ui.layout_text("abc", 14.0, None);
            ui.paint_galley(vec2(0.0, 0.0), &g, Color::WHITE);
            ui.paint_galley_turned(vec2(100.0, 100.0), &g, Color::WHITE, angle);
        });
        h.step();
        let glyphs: Vec<Quad> = h.output().quads.iter().filter(|q| q.kind == kind::GLYPH).copied().collect();
        let center = |q: &Quad| vec2((q.rect[0] + q.rect[2]) / 2.0, (q.rect[1] + q.rect[3]) / 2.0);
        for q in &glyphs[..3] {
            assert_eq!(q.radius, 0.0, "level text isn't turned");
            level.push(center(q));
        }
        for (q, flat) in glyphs[3..].iter().zip(&level) {
            assert_eq!(q.radius, angle);
            let at = center(q) - vec2(100.0, 100.0);
            let (s, c) = angle.sin_cos();
            let want = vec2(flat.x * c - flat.y * s, flat.x * s + flat.y * c);
            assert!((at - want).length() < 0.01, "{at:?} is {want:?} turned");
        }
    }

    #[test]
    fn a_galley_the_app_cut_short_is_drawn_as_it_now_is() {
        // An app writing a note letter by letter draws the first few of its glyphs
        let mut h = crate::Harness::new(|ui| {
            let mut g = ui.layout_text("Hello, world", 14.0, None);
            g.glyphs.truncate(3);
            ui.paint_galley(vec2(10.0, 10.0), &g, Color::WHITE);
        });
        h.step();
        assert_eq!(h.output().quads.iter().filter(|q| q.kind == kind::GLYPH).count(), 3);
    }

    /// Letters sitting on the baseline, round (a, c, e, o, S, C, O) and flat (x, n, i, H): on a
    /// line of text they end on one pixel row, at any scale and wherever the line is placed
    /// (2026-12-06: round letters drew a faint row under the rest, and text placed between
    /// pixels had its glyphs' bottom rows sampled half or not at all, glyph by glyph).
    #[test]
    fn letters_on_the_baseline_end_on_the_same_pixel_row() {
        const TEXT: &str = "SkiCaroUdate WaitForScreenshots Write with AI acexnuoHO";
        let letters = TEXT.chars().filter(|c| !c.is_whitespace()).count();
        for ppp in [1.0f32, 1.25, 1.5, 2.0] {
            for size in [13.0f32, 14.0, 15.0, 16.0] {
                let ys = [0.0f32, 0.3, 0.5, 0.75, 10.0 + 1.0 / 3.0];
                let mut h = crate::Harness::new(|ui| {
                    let g = ui.layout_text(TEXT, size, None);
                    let rich = ui.ctx.fonts.layout_spans(&[(TEXT, crate::text::SpanStyle::new(crate::text::FontId::DEFAULT, size))], None);
                    let colors = [SpanColors { text: Color::WHITE, background: Color::BLACK }];
                    for (i, y) in ys.iter().enumerate() {
                        let pos = vec2(3.6 + i as f32 * 0.21, 20.0 + 40.0 * i as f32 + y);
                        ui.paint_galley(pos, &g, Color::WHITE);
                        ui.paint_rich_galley(pos + vec2(0.0, 200.0), &rich, &colors);
                        ui.paint_galley_turned(pos + vec2(0.0, 400.0), &g, Color::WHITE, 0.0);
                    }
                });
                h.ctx().set_pixels_per_point(ppp);
                h.step();
                let glyphs: Vec<Quad> = h.output().quads.iter().filter(|q| q.kind == kind::GLYPH).copied().collect();
                assert_eq!(glyphs.len(), letters * ys.len() * 3, "every letter is drawn");
                let atlas = h.ctx().fonts.atlas();
                let (n, px) = (atlas.size(), atlas.pixels());
                for (line, quads) in glyphs.chunks(letters).enumerate() {
                    let bottoms: Vec<f32> = quads
                        .iter()
                        .map(|q| {
                            let top = q.rect[1] * ppp;
                            assert!((top - top.round()).abs() < 1e-3, "ppp {ppp}, {size} pt, line {line}: a glyph placed between pixel rows, at {top}");
                            let [x0, y0, x1, y1] = q.uv.map(|v| v as u32);
                            let inked = (y0..y1).rev().find(|&y| (x0..x1).any(|x| px[((y * n + x) * 4 + 3) as usize] > 0)).expect("a letter has ink");
                            top.round() + (inked - y0 + 1) as f32
                        })
                        .collect();
                    assert!(bottoms.iter().all(|&b| b == bottoms[0]), "ppp {ppp}, {size} pt, line {line}: the letters' ink ends on pixel rows {bottoms:?}");
                }
            }
        }
    }
}
