//! A theme's character beyond its colours: how headings are drawn and what is beside them, how
//! groups and panels are framed, and the pattern behind them. Task Proxy's themes are made of
//! these (see the `themes` feature).

use crate::geom::{Color, Rect, Vec2, vec2};
use crate::paint::{LayerId, Painter, Quad, kind};
use crate::text::Galley;
use crate::theme::Theme;

/// How headings are drawn.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum HeadingStyle {
    /// In the strong text colour, as before themes had a heading style.
    #[default]
    Plain,
    /// In the theme's first heading colour.
    Solid,
    /// Running from the first heading colour to the second, left to right.
    Gradient,
    /// In the first heading colour (the neon themes'), crisp.
    Glow,
    /// In the strong text colour, over a marker stroke of the second heading colour.
    Highlight,
    /// In the first heading colour, with a hard shadow of the strong text colour.
    Shadow,
}

/// The one of `all` named `name`, as its variant is spelled, ignoring case and spaces at its ends
/// (`"neon"` for `SegmentLook::Neon`): how a theme written as data names its look.
fn by_name<T: Copy + std::fmt::Debug>(all: &[T], name: &str) -> Option<T> {
    let name = name.trim();
    all.iter().copied().find(|v| format!("{v:?}").eq_ignore_ascii_case(name))
}

impl HeadingStyle {
    /// Every heading style.
    pub const ALL: [HeadingStyle; 6] = [HeadingStyle::Plain, HeadingStyle::Solid, HeadingStyle::Gradient, HeadingStyle::Glow, HeadingStyle::Highlight, HeadingStyle::Shadow];

    /// The heading style named `name`, ignoring case (`"gradient"`).
    pub fn named(name: &str) -> Option<HeadingStyle> {
        by_name(&HeadingStyle::ALL, name)
    }
}

/// A pattern drawn faintly behind panels (`Ui::paint_background`), tiled across the window.
/// Drawn by the shader (ui.wgsl's `pattern`), in this order.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Texture {
    Noise,
    Grid,
    Blueprint,
    Dots,
    Halftone,
    Iso,
    Hatch,
    Stripes,
    Scan,
    Waves,
    Dunes,
    Grain,
    Topo,
    Circuit,
    Stars,
    Bubbles,
    Leaves,
    Petals,
    Confetti,
    Rain,
    Craters,
    Streaks,
    Tiles,
    Hex,
    Ruled,
    Triangles,
}

impl Texture {
    /// Every texture, in the shader's order.
    pub const ALL: [Texture; 26] = [
        Texture::Noise, Texture::Grid, Texture::Blueprint, Texture::Dots, Texture::Halftone, Texture::Iso, Texture::Hatch,
        Texture::Stripes, Texture::Scan, Texture::Waves, Texture::Dunes, Texture::Grain, Texture::Topo, Texture::Circuit,
        Texture::Stars, Texture::Bubbles, Texture::Leaves, Texture::Petals, Texture::Confetti, Texture::Rain, Texture::Craters,
        Texture::Streaks, Texture::Tiles, Texture::Hex, Texture::Ruled, Texture::Triangles,
    ];

    /// The texture named `name`, ignoring case (`"scan"`).
    pub fn named(name: &str) -> Option<Texture> {
        by_name(&Texture::ALL, name)
    }

    /// Its number in the shader.
    pub fn index(self) -> u32 {
        self as u32
    }

    /// Whether its pieces are each drawn in one of the theme's `texture_colors` (confetti's are),
    /// rather than all in `texture_color`.
    pub fn in_colors(self) -> bool {
        self == Texture::Confetti
    }
}

/// Soft lights behind the page (Task Proxy's glows): from beyond its top right corner, its
/// bottom left, or both, in the theme's `glow_colors`.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum Glows {
    #[default]
    None,
    Top,
    Bottom,
    Both,
}

impl Glows {
    /// Every choice of glows.
    pub const ALL: [Glows; 4] = [Glows::None, Glows::Top, Glows::Bottom, Glows::Both];

    /// The glows named `name`, ignoring case (`"both"`).
    pub fn named(name: &str) -> Option<Glows> {
        by_name(&Glows::ALL, name)
    }

    /// Whether the light from the top right (`top`) or the one from the bottom left is on.
    pub fn has(self, top: bool) -> bool {
        matches!((self, top), (Glows::Both, _) | (Glows::Top, true) | (Glows::Bottom, false))
    }
}

/// How far a page's background is blurred under a glass segment: CSS's `blur(6px)`, as Task
/// Proxy's glass look has it.
pub const GLASS_BLUR: f32 = 6.0;

/// The quads that draw the theme's texture over `area` (rounded by `radius`), blurred over `blur`
/// points: one, or one for each of its colours (`Texture::in_colors`). None without a texture.
pub(crate) fn texture_quads(area: Rect, radius: f32, blur: f32, theme: &Theme) -> Vec<Quad> {
    let Some(t) = theme.texture else { return Vec::new() };
    let quad = |color: Color, piece: [f32; 2]| Quad {
        rect: [area.min.x, area.min.y, area.max.x, area.max.y],
        uv: [t.index() as f32, blur, piece[0], piece[1]],
        color: color.0,
        radius,
        kind: kind::TEXTURE,
        ..Default::default()
    };
    match theme.texture_colors {
        Some(colors) if t.in_colors() => colors.iter().enumerate().filter(|(_, c)| c.0[3] > 0.0).map(|(k, &c)| quad(c, [k as f32, colors.len() as f32])).collect(),
        _ if theme.texture_color.0[3] > 0.0 => vec![quad(theme.texture_color, [0.0, 0.0])],
        _ => Vec::new(),
    }
}

/// The quads that draw the theme's glows over `area` (rounded by `radius`) of a page `page`, as
/// Task Proxy's are: `radial-gradient(1000px 560px at 88% -8%, first, transparent 62%)` and
/// `radial-gradient(900px 520px at -10% 108%, second, transparent 60%)`.
pub(crate) fn glow_quads(page: Rect, area: Rect, radius: f32, theme: &Theme) -> Vec<Quad> {
    let lights = [(true, vec2(0.88, -0.08), vec2(1000.0, 560.0) * 0.62, theme.glow_colors[0]), (false, vec2(-0.10, 1.08), vec2(900.0, 520.0) * 0.60, theme.glow_colors[1])];
    lights
        .into_iter()
        .filter(|&(top, _, _, color)| theme.glows.has(top) && color.0[3] > 0.0)
        .map(|(_, at, radii, color)| {
            let centre = page.min + vec2(page.width() * at.x, page.height() * at.y);
            Quad {
                rect: [area.min.x, area.min.y, area.max.x, area.max.y],
                uv: [centre.x, centre.y, radii.x, radii.y],
                color: color.0,
                radius,
                kind: kind::GLOW,
                ..Default::default()
            }
        })
        .collect()
}

/// A small picture beside headings, in the theme's mark colours.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Mark {
    Diamond,
    Cube,
    Squiggle,
    Rule,
    Circle,
    Triangle,
    Star,
    Sparkle,
    Leaf,
    Flower,
    Sprout,
    Bolt,
    Chip,
    Marker,
    Burst,
    Mountain,
    Bean,
    Quill,
    Sun,
    Tile,
    Moon,
    Cloud,
    Stormcloud,
    Wave,
    Feather,
    Planet,
    Comet,
    Drop,
    Shell,
    Crosshair,
}

impl Mark {
    /// Every mark.
    pub const ALL: [Mark; 30] = [
        Mark::Diamond, Mark::Cube, Mark::Squiggle, Mark::Rule, Mark::Circle, Mark::Triangle, Mark::Star, Mark::Sparkle,
        Mark::Leaf, Mark::Flower, Mark::Sprout, Mark::Bolt, Mark::Chip, Mark::Marker, Mark::Burst, Mark::Mountain, Mark::Bean,
        Mark::Quill, Mark::Sun, Mark::Tile, Mark::Moon, Mark::Cloud, Mark::Stormcloud, Mark::Wave, Mark::Feather, Mark::Planet,
        Mark::Comet, Mark::Drop, Mark::Shell, Mark::Crosshair,
    ];

    /// The mark named `name`, ignoring case (`"star"`).
    pub fn named(name: &str) -> Option<Mark> {
        by_name(&Mark::ALL, name)
    }
}

/// How groups and panels are framed.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum SegmentLook {
    /// A rounded rectangle in the group colour, as before themes had segment looks.
    #[default]
    Plain,
    /// Very round, with a faint outline.
    Glass,
    /// Set into the page: lit from the top left, shaded at the bottom right.
    Carved,
    /// Drawn by hand: uneven corners, a dark outline and an offset shadow.
    Sketch,
    /// Raised on a soft shadow.
    Card,
    /// A sheet: nearly square, a thin edge and a close shadow.
    Paper,
    /// Outlined in the first heading colour, glowing.
    Neon,
    /// A thick dark outline and a hard offset shadow.
    Comic,
    /// Opposite corners very round, the others nearly square.
    Organic,
    /// Round ends.
    Pill,
    /// The top left and bottom right corners cut off.
    Angled,
    /// A bar of the first heading colour down the left.
    Ruled,
    /// A dashed outline.
    Dashed,
}

impl SegmentLook {
    /// Every look.
    pub const ALL: [SegmentLook; 13] = [
        SegmentLook::Plain, SegmentLook::Glass, SegmentLook::Carved, SegmentLook::Sketch, SegmentLook::Card, SegmentLook::Paper,
        SegmentLook::Neon, SegmentLook::Comic, SegmentLook::Organic, SegmentLook::Pill, SegmentLook::Angled, SegmentLook::Ruled,
        SegmentLook::Dashed,
    ];

    /// The look named `name`, ignoring case (`"neon"`).
    pub fn named(name: &str) -> Option<SegmentLook> {
        by_name(&SegmentLook::ALL, name)
    }

    /// The most quads a frame in this look takes (reserved behind its content before its size
    /// is known): a see-through glass one's page under it, blurred, is the most (its colour,
    /// four colours of texture, two glows, its fill and its edge).
    pub(crate) const MAX_QUADS: usize = 9;

    /// The radius of each corner (top left, top right, bottom right, bottom left), negative to
    /// cut it off, given the theme's own radius.
    pub fn radii(self, radius: f32) -> [f32; 4] {
        match self {
            SegmentLook::Plain => [radius; 4],
            SegmentLook::Glass => [14.0; 4],
            SegmentLook::Carved => [3.0; 4],
            SegmentLook::Sketch => [14.0, 6.0, 12.0, 5.0],
            SegmentLook::Card => [10.0; 4],
            SegmentLook::Paper | SegmentLook::Comic | SegmentLook::Dashed => [2.0; 4],
            SegmentLook::Neon => [4.0; 4],
            SegmentLook::Organic => [28.0, 6.0, 28.0, 6.0],
            SegmentLook::Pill => [22.0; 4],
            SegmentLook::Angled => [-16.0, 0.0, -16.0, 0.0],
            SegmentLook::Ruled => [0.0, 8.0, 8.0, 0.0],
        }
    }

    /// The quads that draw a frame `r` filled with `fill` in this look, in drawing order: shadows,
    /// the fill, then edges. A see-through glass frame shows the page under it blurred, as Task
    /// Proxy's glass look's `backdrop-filter: blur(6px)` does: the page's colour, texture and (for
    /// a page painted at `page`, `Ui::paint_background`) its glows.
    pub(crate) fn quads(self, r: Rect, fill: Color, theme: &Theme, page: Option<Rect>) -> Vec<Quad> {
        let radii = self.radii(theme.radius);
        let ink = theme.strong_text;
        let a = theme.heading_colors[0];
        let dark = theme.is_dark();
        let shade = |o: f32| Color::BLACK.alpha(o);
        let mut q = Vec::new();
        match self {
            SegmentLook::Plain => q.push(solid(r, fill, theme.radius)),
            SegmentLook::Glass => {
                if fill.0[3] < 1.0 {
                    q.push(boxed(r, theme.panel_bg, radii, 0.0, false));
                    q.extend(texture_quads(r, radii[0], GLASS_BLUR, theme));
                    if let Some(page) = page {
                        q.extend(glow_quads(page, r, radii[0], theme));
                    }
                }
                q.push(boxed(r, fill, radii, 0.0, false));
                q.push(boxed(r, ink.alpha(0.12), radii, 1.0, false));
            }
            SegmentLook::Carved => {
                q.push(shadow(r.translate(vec2(0.0, 2.0)), shade(if dark { 0.35 } else { 0.10 }), 3.0, 4.0));
                q.push(boxed(r, fill, radii, 0.0, false));
                let light = Color::WHITE.alpha(if dark { 0.07 } else { 0.7 });
                let dim = shade(if dark { 0.45 } else { 0.14 });
                q.push(solid(Rect::from_min_max(r.min + vec2(2.0, 0.0), vec2(r.max.x - 2.0, r.min.y + 1.0)), light, 0.0));
                q.push(solid(Rect::from_min_max(r.min + vec2(0.0, 2.0), vec2(r.min.x + 1.0, r.max.y - 2.0)), light, 0.0));
                q.push(solid(Rect::from_min_max(vec2(r.min.x + 2.0, r.max.y - 1.0), r.max - vec2(2.0, 0.0)), dim, 0.0));
                q.push(solid(Rect::from_min_max(vec2(r.max.x - 1.0, r.min.y + 2.0), r.max - vec2(0.0, 2.0)), dim, 0.0));
            }
            SegmentLook::Sketch => {
                q.push(boxed(r.translate(vec2(2.0, 3.0)), ink.alpha(0.35), radii, 0.0, false));
                q.push(boxed(r, fill, radii, 0.0, false));
                q.push(boxed(r, ink.alpha(0.7), radii, 1.6, false));
            }
            SegmentLook::Card => {
                q.push(shadow(r.translate(vec2(0.0, 6.0)), shade(if dark { 0.25 } else { 0.08 }), 10.0, 9.0));
                q.push(shadow(r.translate(vec2(0.0, 1.0)), shade(if dark { 0.30 } else { 0.08 }), 10.0, 1.0));
                q.push(boxed(r, fill, radii, 0.0, false));
            }
            SegmentLook::Paper => {
                q.push(shadow(r.translate(vec2(0.0, 1.0)), shade(if dark { 0.40 } else { 0.18 }), 2.0, 1.5));
                q.push(boxed(r, fill, radii, 0.0, false));
                q.push(boxed(r.expand(1.0), shade(if dark { 0.20 } else { 0.04 }), [3.0; 4], 1.0, false));
            }
            SegmentLook::Neon => {
                q.push(shadow(r, a.alpha(0.45), 4.0, 5.0));
                q.push(boxed(r, fill, radii, 0.0, false));
                q.push(boxed(r.expand(-1.0), a.alpha(0.15), [3.0; 4], 5.0, false));
                q.push(boxed(r, a, radii, 1.0, false));
            }
            SegmentLook::Comic => {
                q.push(boxed(r.translate(vec2(6.0, 6.0)), ink, radii, 0.0, false));
                q.push(boxed(r, fill, radii, 0.0, false));
                q.push(boxed(r, ink, radii, 3.0, false));
            }
            SegmentLook::Organic => {
                q.push(boxed(r, fill, radii, 0.0, false));
                q.push(boxed(r, a.alpha(0.25), radii, 1.0, false));
            }
            SegmentLook::Pill => q.push(boxed(r, fill, radii, 0.0, false)),
            // (Its gradient in place of the groups' colour, at the fill's alpha)
            SegmentLook::Angled => match theme.group_gradient {
                Some([from, to]) if fill.0[..3] == theme.group_bg.0[..3] => q.push(gradient(r, from.alpha(fill.0[3]), to.alpha(fill.0[3]), radii, 135.0)),
                _ => q.push(boxed(r, fill, radii, 0.0, false)),
            },
            SegmentLook::Ruled => {
                q.push(boxed(r, fill, radii, 0.0, false));
                q.push(solid(Rect::from_min_max(r.min, vec2(r.min.x + 4.0, r.max.y)), a, 0.0));
            }
            SegmentLook::Dashed => {
                q.push(boxed(r, fill, radii, 0.0, false));
                q.push(boxed(r, a.alpha(0.6), radii, 1.0, true));
            }
        }
        q
    }
}

fn solid(r: Rect, color: Color, radius: f32) -> Quad {
    Quad { rect: [r.min.x, r.min.y, r.max.x, r.max.y], color: color.0, radius, kind: kind::SOLID, ..Default::default() }
}

fn boxed(r: Rect, color: Color, radii: [f32; 4], border: f32, dashed: bool) -> Quad {
    let kind = if dashed { kind::DASHED_BOX } else { kind::BOX };
    Quad { rect: [r.min.x, r.min.y, r.max.x, r.max.y], uv: radii, color: color.0, border, kind, ..Default::default() }
}

fn gradient(r: Rect, from: Color, to: Color, radii: [f32; 4], degrees: f32) -> Quad {
    Quad { rect: [r.min.x, r.min.y, r.max.x, r.max.y], uv: radii, color: from.0, radius: degrees, kind: kind::GRADIENT, extra: crate::paint::pack_rgba8(to), ..Default::default() }
}

fn shadow(r: Rect, color: Color, radius: f32, blur: f32) -> Quad {
    let q = r.expand(blur);
    Quad { rect: [q.min.x, q.min.y, q.max.x, q.max.y], color: color.0, radius, border: blur, kind: kind::SHADOW, ..Default::default() }
}

/// Draws laid-out heading text at `pos` in the theme's heading style.
pub(crate) fn paint_heading(p: &mut Painter, layer: LayerId, clip: Rect, pos: Vec2, galley: &Galley, theme: &Theme) {
    let [a, b] = theme.heading_colors;
    match theme.heading_style {
        HeadingStyle::Plain => p.text(layer, clip, pos, galley, theme.strong_text),
        HeadingStyle::Solid => p.text(layer, clip, pos, galley, a),
        HeadingStyle::Gradient => p.text_gradient(layer, clip, pos, galley, a, b),
        // (In its colour, crisp: a halo of faint copies round it blurred the text and made it harder to read, and the
        // web app's headings had none; 2026-12-05, Erik)
        HeadingStyle::Glow => p.text(layer, clip, pos, galley, a),
        HeadingStyle::Highlight => {
            let h = galley.size.y;
            let mark = Rect::from_min_max(pos + vec2(-1.0, h * 0.58), pos + vec2(galley.size.x + 1.0, h * 0.9));
            p.rect(layer, clip, mark, b.alpha(crate::theme::HIGHLIGHT_ALPHA), 1.0);
            p.text(layer, clip, pos, galley, theme.strong_text);
        }
        HeadingStyle::Shadow => {
            p.text(layer, clip, pos + vec2(2.0, 2.0), galley, theme.strong_text.alpha(0.85));
            p.text(layer, clip, pos, galley, a);
        }
    }
}

/// Draws `mark` filling the square `r`, in colours `c` (two accents and a third).
pub(crate) fn paint_mark(p: &mut Painter, layer: LayerId, clip: Rect, r: Rect, mark: Mark, c: [Color; 3]) {
    let mut m = MarkPen { p, layer, clip, origin: r.min, unit: r.width() / 24.0 };
    let [a, b, third] = c;
    match mark {
        Mark::Diamond => {
            m.tri((12.0, 2.0), (22.0, 12.0), (2.0, 12.0), a);
            m.tri((2.0, 12.0), (22.0, 12.0), (12.0, 22.0), b);
        }
        Mark::Cube => {
            m.quad([(12.0, 2.0), (21.0, 7.0), (12.0, 12.0), (3.0, 7.0)], a);
            m.quad([(3.0, 7.0), (12.0, 12.0), (12.0, 22.0), (3.0, 17.0)], b);
            m.quad([(21.0, 7.0), (21.0, 17.0), (12.0, 22.0), (12.0, 12.0)], third);
        }
        Mark::Squiggle => {
            for (y, phase) in [(9.0, 0.0), (13.0, 1.0), (17.0, 2.0)] {
                m.wave(4.0, 20.0, y, 1.2, 8.0, phase, 2.0, a);
            }
        }
        Mark::Rule => {
            m.line((2.0, 12.0), (9.0, 12.0), 1.5, a);
            m.line((15.0, 12.0), (22.0, 12.0), 1.5, a);
            m.quad([(12.0, 8.0), (16.0, 12.0), (12.0, 16.0), (8.0, 12.0)], b);
        }
        Mark::Circle => {
            m.circle((12.0, 12.0), 8.0, a);
            m.circle((15.0, 9.0), 3.0, b.alpha(0.8 * b.0[3]));
        }
        Mark::Triangle => {
            m.tri((12.0, 3.0), (22.0, 21.0), (2.0, 21.0), a);
            m.tri((12.0, 3.0), (17.0, 21.0), (2.0, 21.0), b.alpha(0.7 * b.0[3]));
        }
        Mark::Star => {
            m.star((12.0, 12.5), 5, 11.0, 4.6, b);
            m.star((12.0, 12.5), 5, 9.6, 4.0, a);
        }
        Mark::Sparkle => {
            m.star((12.0, 12.0), 4, 11.0, 2.6, a);
            m.circle((20.0, 4.0), 2.0, b);
        }
        Mark::Leaf => {
            m.quad([(4.0, 20.0), (6.0, 10.0), (21.0, 3.0), (16.0, 16.0)], a);
            m.line((4.0, 20.0), (15.0, 9.0), 1.5, b);
        }
        Mark::Flower => {
            for at in [(12.0, 6.0), (18.0, 12.0), (12.0, 18.0), (6.0, 12.0)] {
                m.circle(at, 4.0, a);
            }
            m.circle((12.0, 12.0), 3.0, b);
        }
        Mark::Sprout => {
            m.line((12.0, 22.0), (12.0, 11.0), 2.0, b);
            m.quad([(12.0, 12.0), (5.0, 10.0), (3.0, 3.0), (10.0, 5.0)], a);
            m.quad([(12.0, 10.0), (14.0, 4.0), (21.0, 2.0), (19.0, 8.0)], a);
        }
        Mark::Bolt => {
            m.quad([(14.0, 1.0), (4.0, 14.0), (11.0, 14.0), (13.0, 9.0)], a);
            m.quad([(13.0, 9.0), (11.0, 14.0), (9.0, 23.0), (20.0, 9.0)], a);
        }
        Mark::Chip => {
            for x in [9.0, 15.0] {
                m.line((x, 2.0), (x, 22.0), 1.6, b);
                m.line((2.0, x), (22.0, x), 1.6, b);
            }
            m.rect((6.0, 6.0), (18.0, 18.0), 2.0, a);
        }
        Mark::Marker => {
            m.quad([(6.0, 14.0), (16.0, 4.0), (20.0, 8.0), (10.0, 18.0)], a);
            m.tri((3.0, 21.0), (6.0, 14.0), (10.0, 18.0), b);
        }
        Mark::Burst => {
            m.star((12.0, 12.0), 12, 11.5, 7.5, b);
            m.star((12.0, 12.0), 12, 10.5, 6.8, a);
        }
        Mark::Mountain => {
            m.tri((1.0, 21.0), (9.0, 7.0), (17.0, 21.0), a);
            m.tri((11.0, 21.0), (17.0, 11.0), (23.0, 21.0), a);
            m.quad([(9.0, 7.0), (11.5, 11.0), (9.0, 12.5), (6.5, 11.0)], b);
        }
        Mark::Bean => {
            m.rect((5.0, 2.0), (19.0, 22.0), 7.0, a);
            m.line((9.0, 5.0), (12.0, 12.0), 1.6, b);
            m.line((12.0, 12.0), (15.0, 19.0), 1.6, b);
        }
        Mark::Quill => {
            m.quad([(21.0, 2.0), (11.0, 7.0), (5.0, 18.0), (7.0, 19.0)], a);
            m.line((3.0, 22.0), (7.0, 17.0), 1.8, b);
        }
        Mark::Sun => {
            for i in 0..8 {
                let t = i as f32 * std::f32::consts::FRAC_PI_4;
                m.line((12.0 + 7.5 * t.cos(), 12.0 + 7.5 * t.sin()), (12.0 + 11.0 * t.cos(), 12.0 + 11.0 * t.sin()), 1.6, b);
            }
            m.circle((12.0, 12.0), 5.0, a);
        }
        Mark::Tile => {
            m.rect((3.0, 3.0), (11.0, 11.0), 0.0, a);
            m.rect((13.0, 13.0), (21.0, 21.0), 0.0, a);
            m.rect((13.0, 3.0), (21.0, 11.0), 0.0, b);
            m.rect((3.0, 13.0), (11.0, 21.0), 0.0, b);
        }
        Mark::Moon => {
            m.crescent((12.0, 12.0), 10.0, 6.0, a);
            m.circle((19.0, 5.0), 1.3, b);
        }
        Mark::Cloud | Mark::Stormcloud => {
            let dy = if mark == Mark::Stormcloud { -4.0 } else { 0.0 };
            m.circle((8.0, 15.0 + dy), 4.0, a);
            m.circle((13.0, 10.0 + dy), 6.0, a);
            m.circle((18.0, 14.5 + dy), 4.5, a);
            m.rect((8.0, 13.0 + dy), (18.0, 19.0 + dy), 0.0, a);
            if mark == Mark::Cloud {
                m.line((6.0, 19.0), (18.0, 19.0), 1.5, b);
            } else {
                m.quad([(12.0, 13.0), (9.0, 18.0), (12.0, 18.0), (15.0, 13.0)], b);
                m.tri((12.0, 17.0), (10.0, 23.0), (15.0, 16.0), b);
            }
        }
        Mark::Wave => {
            m.wave(1.0, 23.0, 10.0, 1.5, 16.0, 0.0, 2.2, a);
            m.wave(1.0, 23.0, 16.0, 1.5, 16.0, 0.0, 2.2, b);
        }
        Mark::Feather => {
            m.quad([(20.0, 3.0), (9.0, 8.0), (5.0, 19.0), (15.0, 14.0)], a.alpha(0.85 * a.0[3]));
            m.line((3.0, 21.0), (15.0, 9.0), 1.5, b);
        }
        Mark::Planet => {
            m.circle((12.0, 12.0), 6.5, a);
            m.ellipse((12.0, 12.0), 11.0, 3.5, -0.35, 1.6, b);
        }
        Mark::Comet => {
            m.line((14.0, 10.0), (2.0, 22.0), 1.6, b);
            m.line((12.0, 7.0), (4.0, 15.0), 1.6, b);
            m.line((17.0, 12.0), (10.0, 19.0), 1.6, b);
            m.circle((17.0, 7.0), 4.0, a);
        }
        Mark::Drop => {
            m.tri((12.0, 2.0), (5.6, 13.0), (18.4, 13.0), a);
            m.circle((12.0, 15.0), 7.0, a);
            m.line((9.0, 15.0), (12.0, 18.0), 1.6, b);
        }
        Mark::Shell => {
            m.fan((12.0, 21.0), (12.0, 10.0), 9.5, a);
            for to in [(8.0, 5.0), (12.0, 4.0), (16.0, 5.0)] {
                m.line((12.0, 21.0), to, 1.2, b);
            }
        }
        Mark::Crosshair => {
            m.ring((12.0, 12.0), 7.0, 2.0, a);
            m.line((12.0, 1.0), (12.0, 7.0), 2.0, b);
            m.line((12.0, 17.0), (12.0, 23.0), 2.0, b);
            m.line((1.0, 12.0), (7.0, 12.0), 2.0, b);
            m.line((17.0, 12.0), (23.0, 12.0), 2.0, b);
        }
    }
}

/// Draws a mark's shapes, given in a 24 by 24 box as Task Proxy's are, into the mark's square.
struct MarkPen<'a> {
    p: &'a mut Painter,
    layer: LayerId,
    clip: Rect,
    origin: Vec2,
    unit: f32,
}

type P = (f32, f32);

impl MarkPen<'_> {
    fn at(&self, (x, y): P) -> Vec2 {
        self.origin + vec2(x, y) * self.unit
    }
    fn quad(&mut self, c: [P; 4], color: Color) {
        let c = c.map(|p| self.at(p));
        self.p.corners(self.layer, self.clip, c, color);
    }
    fn tri(&mut self, a: P, b: P, c: P, color: Color) {
        self.quad([a, b, c, c], color);
    }
    fn line(&mut self, a: P, b: P, w: f32, color: Color) {
        let (a, b) = (self.at(a), self.at(b));
        let d = b - a;
        let len = d.length().max(1e-4);
        let n = vec2(-d.y, d.x) * (w * self.unit * 0.5 / len);
        self.p.corners(self.layer, self.clip, [a + n, b + n, b - n, a - n], color);
    }
    fn rect(&mut self, a: P, b: P, radius: f32, color: Color) {
        let r = Rect::from_min_max(self.at(a), self.at(b));
        self.p.rect(self.layer, self.clip, r, color, radius * self.unit);
    }
    fn circle(&mut self, c: P, r: f32, color: Color) {
        self.rect((c.0 - r, c.1 - r), (c.0 + r, c.1 + r), r, color);
    }
    fn ring(&mut self, c: P, r: f32, w: f32, color: Color) {
        let rect = Rect::from_min_max(self.at((c.0 - r - w * 0.5, c.1 - r - w * 0.5)), self.at((c.0 + r + w * 0.5, c.1 + r + w * 0.5)));
        self.p.rect_stroke(self.layer, self.clip, rect, color, rect.width() * 0.5, w * self.unit);
    }
    /// A star of `points` points, `outer` and `inner` its radii, its first point up.
    fn star(&mut self, c: P, points: u32, outer: f32, inner: f32, color: Color) {
        let n = points * 2;
        let pt = |i: u32| {
            let t = -std::f32::consts::FRAC_PI_2 + i as f32 * std::f32::consts::TAU / n as f32;
            let r = if i.is_multiple_of(2) { outer } else { inner };
            (c.0 + r * t.cos(), c.1 + r * t.sin())
        };
        for i in (0..n).step_by(2) {
            self.quad([c, pt((i + n - 1) % n), pt(i), pt(i + 1)], color);
        }
    }
    /// A wavy line from x `x0` to `x1` round height `y`.
    #[allow(clippy::too_many_arguments)]
    fn wave(&mut self, x0: f32, x1: f32, y: f32, amp: f32, period: f32, phase: f32, w: f32, color: Color) {
        let steps = 12;
        let pt = |i: u32| {
            let x = x0 + (x1 - x0) * i as f32 / steps as f32;
            (x, y - amp * (x * std::f32::consts::TAU / period + phase).sin())
        };
        for i in 0..steps {
            self.line(pt(i), pt(i + 1), w, color);
        }
    }
    /// A crescent opening to the right: a band round the left of a circle, thickest in the
    /// middle.
    fn crescent(&mut self, c: P, r: f32, thick: f32, color: Color) {
        let steps = 16;
        let pt = |i: u32, inset: bool| {
            let s = i as f32 / steps as f32;
            let t = (0.3 + 1.4 * s) * std::f32::consts::PI;
            let rr = if inset { r - thick * (s * std::f32::consts::PI).sin() } else { r };
            (c.0 + rr * t.cos(), c.1 - rr * t.sin())
        };
        for i in 0..steps {
            self.quad([pt(i, false), pt(i + 1, false), pt(i + 1, true), pt(i, true)], color);
        }
    }
    /// An ellipse's outline, turned by `angle` radians.
    #[allow(clippy::too_many_arguments)]
    fn ellipse(&mut self, c: P, rx: f32, ry: f32, angle: f32, w: f32, color: Color) {
        let steps = 24;
        let (s, k) = angle.sin_cos();
        let pt = |i: u32| {
            let t = i as f32 * std::f32::consts::TAU / steps as f32;
            let (x, y) = (rx * t.cos(), ry * t.sin());
            (c.0 + x * k - y * s, c.1 + x * s + y * k)
        };
        for i in 0..steps {
            self.line(pt(i), pt(i + 1), w, color);
        }
    }
    /// A fan from `tip` to the top half of a circle round `c`.
    fn fan(&mut self, tip: P, c: P, r: f32, color: Color) {
        let steps = 10;
        let pt = |i: u32| {
            let t = std::f32::consts::PI * (1.0 + i as f32 / steps as f32);
            (c.0 + r * t.cos(), c.1 + r * t.sin())
        };
        for i in 0..steps {
            self.tri(tip, pt(i), pt(i + 1), color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::access::Role;
    use crate::harness::Harness;
    use crate::text::FontId;

    /// Each look is found by its name in any case, as a theme written as data names it, and a name
    /// that isn't one finds nothing.
    #[test]
    fn looks_are_found_by_their_names() {
        assert_eq!(HeadingStyle::named("Gradient"), Some(HeadingStyle::Gradient));
        assert_eq!(Texture::named(" scan "), Some(Texture::Scan));
        assert_eq!(Mark::named("stormcloud"), Some(Mark::Stormcloud));
        assert_eq!(SegmentLook::named("NEON"), Some(SegmentLook::Neon));
        assert_eq!(Glows::named("both"), Some(Glows::Both));
        assert_eq!(Glows::named("none"), Some(Glows::None));
        assert_eq!(Mark::named("hedgehog"), None);
        assert_eq!(Texture::named(""), None);
        for t in Texture::ALL {
            assert_eq!(Texture::named(&format!("{t:?}").to_lowercase()), Some(t));
        }
        for m in Mark::ALL {
            assert_eq!(Mark::named(&format!("{m:?}").to_lowercase()), Some(m));
        }
        for s in SegmentLook::ALL {
            assert_eq!(SegmentLook::named(&format!("{s:?}").to_lowercase()), Some(s));
        }
        for h in HeadingStyle::ALL {
            assert_eq!(HeadingStyle::named(&format!("{h:?}").to_lowercase()), Some(h));
        }
    }

    #[test]
    fn every_texture_has_its_place_in_the_shader() {
        for (i, t) in Texture::ALL.iter().enumerate() {
            assert_eq!(t.index(), i as u32, "{t:?}");
        }
        // The shader draws a pattern for each number up to the last
        let shader = include_str!("ui.wgsl");
        assert!(shader.contains(&format!("case {}u:", Texture::ALL.len() - 1)));
    }

    /// A theme made from a palette in `look`, with confetti behind it and glows top and bottom: the most a frame
    /// draws.
    fn busy(segment: SegmentLook) -> Theme {
        let p = crate::theme::Palette::from_hex(true, [0x1b1b29, 0x2d1b4e, 0xff6b6b, 0x3b3b55, 0xffd93d, 0x6bcb77, 0x4d96ff]);
        Theme::from_palette(&p, &crate::theme::Look { texture: Some(Texture::Confetti), glows: Glows::Both, segment, ..Default::default() })
    }

    #[test]
    fn every_look_fits_in_the_quads_reserved_for_it() {
        let r = Rect::from_min_size(vec2(0.0, 0.0), vec2(100.0, 50.0));
        for look in SegmentLook::ALL {
            let theme = busy(look);
            // (See-through, as a page's segment is, with the page under it shown)
            let quads = look.quads(r, theme.segment_bg(), &theme, Some(r));
            assert!(!quads.is_empty() && quads.len() <= SegmentLook::MAX_QUADS, "{look:?}");
        }
    }

    /// The quads of kind `k` drawn by a frame of `f` with `theme`, after the page under them.
    fn drawn(theme: Theme, k: u32, f: fn(&mut crate::Ui)) -> Vec<Quad> {
        let mut h = Harness::new(move |ui| {
            ui.paint_background(Rect::from_min_size(vec2(0.0, 0.0), vec2(800.0, 600.0)));
            f(ui);
        });
        h.ctx().theme = theme;
        h.step();
        h.output().quads.iter().filter(|q| q.kind == k).copied().collect()
    }

    #[test]
    fn glows_light_the_page_from_beyond_the_corners_the_theme_names() {
        for (glows, top, bottom) in [(Glows::None, false, false), (Glows::Top, true, false), (Glows::Bottom, false, true), (Glows::Both, true, true)] {
            let lights = drawn(Theme { glows, ..busy(SegmentLook::Plain) }, kind::GLOW, |_| {});
            // From beyond the top right, and beyond the bottom left
            let from_top = lights.iter().any(|q| q.uv[0] > 400.0 && q.uv[1] < 0.0);
            let from_bottom = lights.iter().any(|q| q.uv[0] < 0.0 && q.uv[1] > 600.0);
            assert_eq!((lights.len(), from_top, from_bottom), (usize::from(top) + usize::from(bottom), top, bottom), "{glows:?}");
        }
    }

    #[test]
    fn confetti_is_drawn_in_each_of_its_colours_and_other_textures_in_one() {
        let theme = busy(SegmentLook::Plain);
        let layers = drawn(theme.clone(), kind::TEXTURE, |_| {});
        let colors: Vec<[f32; 4]> = layers.iter().map(|q| q.color).collect();
        assert_eq!(colors, theme.texture_colors.unwrap().map(|c| c.0));
        // Each its own share of the pieces, of four
        let pieces: Vec<[f32; 2]> = layers.iter().map(|q| [q.uv[2], q.uv[3]]).collect();
        assert_eq!(pieces, [[0.0, 4.0], [1.0, 4.0], [2.0, 4.0], [3.0, 4.0]]);
        let dots = drawn(Theme { texture: Some(Texture::Dots), ..theme }, kind::TEXTURE, |_| {});
        assert_eq!(dots.len(), 1);
        assert_eq!(dots[0].uv[3], 0.0, "all its pieces");
    }

    #[test]
    fn a_see_through_glass_segment_shows_the_page_under_it_blurred() {
        let glass = busy(SegmentLook::Glass);
        // The page's texture sharp (its four colours), then under the segment blurred
        let textures = drawn(glass.clone(), kind::TEXTURE, |ui| {
            ui.segment(8.0, |ui| ui.label("Inside"));
        });
        let blurred: Vec<&Quad> = textures.iter().filter(|q| q.uv[1] > 0.0).collect();
        assert_eq!((textures.len(), blurred.len()), (8, 4));
        assert!(blurred.iter().all(|q| q.uv[1] == GLASS_BLUR && q.rect[3] < 600.0), "within the segment");
        // Its glows too, inside it
        let glows = drawn(glass.clone(), kind::GLOW, |ui| {
            ui.segment(8.0, |ui| ui.label("Inside"));
        });
        assert_eq!(glows.len(), 4);
        // An opaque glass group hides the page: nothing drawn under it
        let opaque = drawn(glass, kind::TEXTURE, |ui| {
            ui.group(|ui| ui.label("Inside"));
        });
        assert!(opaque.iter().all(|q| q.uv[1] == 0.0));
        // Nor another look's segment
        let card = drawn(busy(SegmentLook::Card), kind::TEXTURE, |ui| {
            ui.segment(8.0, |ui| ui.label("Inside"));
        });
        assert!(card.iter().all(|q| q.uv[1] == 0.0));
    }

    #[test]
    fn an_angled_group_is_filled_with_its_gradient_from_top_left_to_bottom_right() {
        let angled = busy(SegmentLook::Angled);
        let [from, to] = angled.group_gradient.unwrap();
        let fills = drawn(angled.clone(), kind::GRADIENT, |ui| {
            ui.group(|ui| ui.label("Inside"));
        });
        assert_eq!(fills.len(), 1);
        let q = fills[0];
        assert_eq!((q.color, q.extra, q.radius), (from.0, crate::paint::pack_rgba8(to), 135.0));
        // Its corners cut off still
        assert_eq!(q.uv, SegmentLook::Angled.radii(angled.radius));
        // A segment's see-through, as its fill is
        let seen = drawn(angled.clone(), kind::GRADIENT, |ui| {
            ui.segment(8.0, |ui| ui.label("Inside"));
        });
        assert_eq!(seen[0].color[3], angled.segment_bg().0[3]);
        // Other looks are filled flat
        assert!(drawn(busy(SegmentLook::Pill), kind::GRADIENT, |ui| {
            ui.group(|ui| ui.label("Inside"));
        }).is_empty());
    }

    #[test]
    fn every_mark_draws_something() {
        let r = Rect::from_min_size(vec2(0.0, 0.0), vec2(24.0, 24.0));
        for mark in Mark::ALL {
            let mut p = Painter::default();
            paint_mark(&mut p, LayerId::Background, Rect::EVERYTHING, r, mark, [Color::WHITE; 3]);
            assert!(!p.finish().0.is_empty(), "{mark:?}");
        }
    }

    const CJK: &[u8] = include_bytes!("../tests/fonts/NotoSansCJK-test.otf");

    #[test]
    fn headings_are_drawn_in_the_first_font_of_the_theme_s_stack_that_there_is() {
        let mut h = Harness::new_state(|ui, font: &mut Option<FontId>| {
            ui.heading("漢字");
            ui.panel("字", |ui| ui.label("inside"));
            *font = Some(ui.layout_heading("漢字").font);
        }, None);
        let cjk = h.ctx().fonts.add_font(CJK).unwrap();
        h.ctx().theme.heading_family = &["Missing Family", "noto sans cjk jp", "serif"];
        h.step();
        assert_eq!(h.ctx().theme.heading_font, Some(cjk));
        assert_eq!(*h.state(), Some(cjk));
        assert_eq!(h.get(Role::Heading, "漢字").level, Some(2));
        h.get(Role::Region, "字");
        // A stack none of whose fonts are there leaves headings in the default font
        h.ctx().theme = Theme { heading_family: &["Missing Family", "sans-serif"], ..Theme::dark() };
        h.step();
        assert_eq!(h.ctx().theme.heading_font, None);
        assert_eq!(*h.state(), Some(FontId::DEFAULT));
    }

    #[test]
    fn headings_in_capitals_are_still_read_as_written() {
        let mut h = Harness::new_state(|ui, shown: &mut Option<Galley>| {
            ui.heading("Lights");
            *shown = Some(ui.layout_heading("Lights"));
        }, None);
        h.ctx().theme.heading_caps = true;
        h.step();
        h.get(Role::Heading, "Lights");
        let size = h.ctx().theme.heading_size;
        let capitals = h.ctx().fonts.layout("LIGHTS", FontId::DEFAULT, size, None);
        assert_eq!(h.state().as_ref(), Some(&capitals));
    }

    #[test]
    fn headings_and_panel_titles_are_spaced_out_by_the_themes_letter_spacing() {
        let mut h = Harness::new_state(|ui, shown: &mut Vec<Galley>| {
            ui.heading("Lights");
            ui.panel("Settings", |ui| ui.label("inside"));
            *shown = vec![ui.layout_heading("Lights"), ui.layout_titled("Settings", ui.theme().text_size)];
        }, Vec::new());
        h.ctx().theme.heading_caps = true;
        h.ctx().theme.heading_spacing = 0.06;
        h.step();
        // Read as written still
        h.get(Role::Heading, "Lights");
        h.get(Role::Region, "Settings");
        let (big, small) = (h.ctx().theme.heading_size, h.ctx().theme.text_size);
        let spaced = |fonts: &mut crate::text::Fonts, text: &str, size: f32| {
            fonts.layout_spans(&[(text, crate::text::SpanStyle { letter_spacing: 0.06 * size, ..crate::text::SpanStyle::new(FontId::DEFAULT, size) })], None)
        };
        let want = vec![spaced(&mut h.ctx().fonts, "LIGHTS", big), spaced(&mut h.ctx().fonts, "SETTINGS", small)];
        assert_eq!(*h.state(), want);
    }

    #[test]
    fn a_glow_heading_is_its_text_once_with_no_halo_to_blur_it() {
        let quads = |style: HeadingStyle| {
            let mut h = crate::Harness::new(move |ui| {
                ui.ctx().theme.heading_style = style;
                ui.heading("Text size");
            });
            h.step();
            h.output().quads.len()
        };
        assert_eq!(quads(HeadingStyle::Glow), quads(HeadingStyle::Solid));
    }

    #[test]
    fn panels_and_groups_in_every_look_hold_their_content_and_headings_every_style() {
        let styles = [HeadingStyle::Plain, HeadingStyle::Solid, HeadingStyle::Gradient, HeadingStyle::Glow, HeadingStyle::Highlight, HeadingStyle::Shadow];
        for (i, look) in SegmentLook::ALL.into_iter().enumerate() {
            let mut h = Harness::new_state(|ui, clicks: &mut u32| {
                ui.heading("Lights");
                ui.panel("Settings", |ui| {
                    if ui.button("Save").clicked() {
                        *clicks += 1;
                    }
                });
                ui.group(|ui| ui.label("Inside a group"));
            }, 0);
            let theme = &mut h.ctx().theme;
            theme.segment = look;
            theme.heading_style = styles[i % styles.len()];
            theme.mark = Some(Mark::ALL[i]);
            theme.texture = Some(Texture::ALL[i]);
            h.step();
            h.get(Role::Heading, "Lights");
            h.get(Role::Region, "Settings");
            h.get(Role::Label, "Inside a group");
            h.click(Role::Button, "Save");
            assert_eq!(*h.state(), 1, "{look:?}");
        }
    }
}
