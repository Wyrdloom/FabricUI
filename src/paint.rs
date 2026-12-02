//! What a frame draws: quads in layers, each run of quads with its clip rect and texture.

use crate::geom::{Color, Rect, Vec2};
use crate::text::Galley;
use std::ops::Range;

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
    /// A glyph: the atlas's alpha (uv in atlas pixels) times the colour.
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
    /// alpha.
    pub const COLOR_GLYPH: u32 = 8;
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
    pub _pad: u32,
}

/// A run of quads drawn with one clip rect and texture.
#[derive(Clone, Debug, PartialEq)]
pub struct DrawCmd {
    /// In UI points; the renderer turns it into a scissor rect.
    pub clip: Rect,
    pub texture: TextureId,
    pub quads: Range<u32>,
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
    fn push(&mut self, clip: Rect, texture: TextureId, q: Quad) {
        // Quads wholly outside the clip are dropped; partly visible ones are scissored
        let r = if q.kind == kind::CORNERS {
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

/// Collects a frame's drawing.
#[derive(Default)]
pub struct Painter {
    pub(crate) layers: [Layer; 3],
}

fn layer_index(l: LayerId) -> usize {
    match l {
        LayerId::Background => 0,
        LayerId::Popup => 1,
        LayerId::Tooltip => 2,
    }
}

impl Painter {
    pub fn quad(&mut self, layer: LayerId, clip: Rect, texture: TextureId, q: Quad) {
        self.layers[layer_index(layer)].push(clip, texture, q);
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

    /// Laid-out text with its top-left at `pos`.
    pub fn text(&mut self, layer: LayerId, clip: Rect, pos: Vec2, galley: &Galley, color: Color) {
        for g in &galley.glyphs {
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
        let l = &mut self.layers[layer_index(layer)];
        let before = l.quads.len();
        l.push(clip, TextureId::FONT, Quad { rect: [clip.min.x, clip.min.y, clip.max.x, clip.max.y], ..Default::default() });
        (l.quads.len() > before).then_some(before)
    }

    pub(crate) fn fill_placeholder(&mut self, layer: LayerId, index: Option<usize>, r: Rect, color: Color, radius: f32) {
        if let Some(i) = index {
            self.layers[layer_index(layer)].quads[i] = Quad {
                rect: [r.min.x, r.min.y, r.max.x, r.max.y],
                color: color.0,
                radius,
                kind: kind::SOLID,
                ..Default::default()
            };
        }
    }

    pub(crate) fn finish(&mut self) -> (Vec<Quad>, Vec<DrawCmd>) {
        let mut quads = Vec::new();
        let mut cmds = Vec::new();
        for l in self.layers.iter_mut() {
            let base = quads.len() as u32;
            quads.append(&mut l.quads);
            for mut c in l.cmds.drain(..) {
                c.quads = c.quads.start + base..c.quads.end + base;
                cmds.push(c);
            }
        }
        (quads, cmds)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::vec2;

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
}
