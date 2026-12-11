//! Icons drawn as Web UI's `webui-icon` draws them from its piped form (`circle_check|backing`,
//! `bell|fill|shade:duo|count:3`): inside a shape (filled, bordered or inverted), filled, in two
//! or three shades, turned, flipped, crossed out, and with a count. The icon's paths are any
//! `Icon`; the shapes are Web UI's own.

use crate::context::Id;
use crate::geom::{Color, Rect, vec2};
use crate::ui::Ui;
use crate::widgets::icon::{Icon, Shade};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

/// The pieces styled icons were last drawn as, by icon, style and colours (`IconStyle::layers_key`): an icon
/// drawn every frame is cut into its pieces once, not each frame (its shape's and slash's path data read, and
/// its paths copied, turned and hashed again for each of a page's icons).
#[derive(Default)]
struct LayerCache {
    layers: HashMap<u64, Arc<Vec<IconLayer>>>,
    /// How many were made (for tests that it's once each).
    #[cfg(test)]
    made: usize,
}

const LAYER_CACHE: Id = Id(0x00fa_b51c_1c07_0002);
/// Styled icons kept before they're all dropped (those still drawn are made again).
const LAYERS_KEPT: usize = 2048;

/// A shape an icon is drawn inside, as `webui-icon`'s `shape` (or a name's `circle_` start).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum IconShape {
    #[default]
    Square,
    Circle,
    Shield,
    Triangle,
    Octo,
    Badge,
    Cloud,
    File,
    Book,
    Gear,
    Chart,
    Calendar,
    Heart,
    Note,
    Scroll,
    Window,
    Tv,
}

impl IconShape {
    /// The shape `webui-icon` names `name` (`tri` and `octogon` too); None for any other name.
    pub fn named(name: &str) -> Option<IconShape> {
        Some(match name {
            "square" => IconShape::Square,
            "circle" => IconShape::Circle,
            "shield" => IconShape::Shield,
            "triangle" | "tri" => IconShape::Triangle,
            "octo" | "octogon" => IconShape::Octo,
            "badge" => IconShape::Badge,
            "cloud" => IconShape::Cloud,
            "file" => IconShape::File,
            "book" => IconShape::Book,
            "gear" => IconShape::Gear,
            "chart" => IconShape::Chart,
            "calendar" => IconShape::Calendar,
            "heart" => IconShape::Heart,
            "note" => IconShape::Note,
            "scroll" => IconShape::Scroll,
            "window" => IconShape::Window,
            "tv" => IconShape::Tv,
            _ => return None,
        })
    }

    /// Its path data, in Web UI's 200-point box round the middle.
    pub fn path_data(self) -> &'static str {
        match self {
            IconShape::Square => "M0 -95Q80 -95 80 -95Q95 -95 95 -80Q95 0 95 0Q95 80 95 80Q95 95 80 95Q0 95 0 95Q-80 95 -80 95Q-95 95 -95 80Q-95 0 -95 0Q-95 -80 -95 -80Q-95 -95 -80 -95z",
            IconShape::Circle => "M1 -93Q31 -91 53 -76Q76 -59 86 -35Q95 -12 92 13Q89 37 72 59Q58 76 37 86Q10 97 -16 92Q-45 85 -64 68Q-85 47 -92 16Q-96 -10 -87 -34Q-76 -60 -56 -75Q-26 -94 1 -93z",
            IconShape::Shield => "M-90 -25Q-90 -75 -90 -75Q-40 -75 0 -90Q50 -75 90 -75Q90 -30 90 -30Q90 -20 90 -20Q90 0 90 0Q90 25 60 50Q0 90 0 90Q-60 50 -60 50Q-90 25 -90 0Q-90 -15 -90 -15z",
            IconShape::Triangle => "M0 -90Q20 -55 20 -55Q40 -20 40 -20Q55 5 55 5Q90 65 90 65Q60 65 60 65Q0 65 0 65Q-55 65 -55 65Q-90 65 -90 65Q-55 5 -55 5Q-40 -20 -40 -20Q-20 -55 -20 -55z",
            IconShape::Octo => "M0 -90Q40 -90 40 -90Q90 -40 90 -40Q90 0 90 0Q90 40 90 40Q40 90 40 90Q0 90 0 90Q-40 90 -40 90Q-90 40 -90 40Q-90 0 -90 0Q-90 -40 -90 -40Q-40 -90 -40 -90z",
            IconShape::Badge => "M-28 68Q0 115 28 68Q86 86 68 28Q115 0 68 -28Q86 -86 28 -68Q1 -115 -28 -68Q-86 -86 -68 -28Q-115 0 -68 28Q-86 86 -28 68Q-28 68 -28 68Q-28 68 -28 68Q-28 68 -28 68z",
            IconShape::Cloud => "M-56 74Q-77 74 -88 56Q-100 38 -90 19Q-80 0 -59 -2Q-64 -30 -46 -53Q-29 -75 0 -76Q29 -77 48 -55Q67 -34 63 -5Q84 -1 93 18Q101 38 89 56Q77 74 56 74Q0 74 -56 74z",
            IconShape::File => "M40 -92Q40 -77 40 -62Q55 -62 70 -62Q55 -77 40 -92Q-9 -92 -58 -92Q-70 -92 -70 -80Q-70 0 -70 80Q-70 92 -58 92Q0 92 58 92Q70 92 70 80Q70 9 70 -62Q55 -77 40 -92z",
            IconShape::Book => "M-62 -92Q-62 0 -62 92Q-68 92 -74 92Q-86 92 -86 80Q-86 0 -86 -80Q-86 -92 -74 -92Q0 -92 74 -92Q86 -92 86 -80Q86 0 86 80Q86 92 74 92Q6 92 -62 92Q-62 0 -62 -92z",
            IconShape::Gear => "M-16 -78Q-15 -83 -14 -87Q-13 -93 -7 -93Q0 -93 7 -93Q13 -93 14 -87Q15 -83 16 -78Q17 -72 22 -70Q28 -67 34 -65Q39 -63 44 -66Q48 -69 52 -72Q57 -75 61 -71Q66 -66 71 -61Q75 -57 72 -52Q69 -48 66 -44Q63 -39 65 -34Q67 -28 70 -22Q72 -17 78 -16Q83 -15 87 -14Q93 -13 93 -7Q93 0 93 7Q93 13 87 14Q83 15 78 16Q72 17 70 22Q67 28 65 34Q63 39 66 44Q69 48 72 52Q75 57 71 61Q66 66 61 71Q57 75 52 72Q48 69 44 66Q39 63 34 65Q28 67 22 70Q17 72 16 78Q15 83 14 87Q13 93 7 93Q0 93 -7 93Q-13 93 -14 87Q-15 83 -16 78Q-17 72 -22 70Q-28 67 -34 65Q-39 63 -44 66Q-48 69 -52 72Q-57 75 -61 71Q-66 66 -71 61Q-75 57 -72 52Q-69 48 -66 44Q-63 39 -65 34Q-67 28 -70 22Q-72 17 -78 16Q-83 15 -87 14Q-93 13 -93 7Q-93 0 -93 -7Q-93 -13 -87 -14Q-83 -15 -78 -16Q-72 -17 -70 -22Q-67 -28 -65 -34Q-63 -39 -66 -44Q-69 -48 -72 -52Q-75 -57 -71 -61Q-66 -66 -61 -71Q-57 -75 -52 -72Q-48 -69 -44 -66Q-39 -63 -34 -65Q-28 -67 -22 -70Q-17 -72 -16 -78z",
            IconShape::Chart => "M-88 -90Q-88 -69 -88 -48Q-88 -28 -88 -7Q-88 35 -88 76Q-88 88 -76 88Q-34 88 7 88Q49 88 90 88Q49 88 7 88Q-34 88 -76 88Q-88 88 -88 76Q-88 35 -88 -7Q-88 -48 -88 -90z",
            IconShape::Calendar => "M-72 -78Q-56 -78 -40 -78Q-40 -87 -40 -96Q-40 -80 -40 -64Q-40 -71 -40 -78Q0 -78 40 -78Q40 -87 40 -96Q40 -80 40 -64Q40 -71 40 -78Q56 -78 72 -78Q84 -78 84 -66Q84 7 84 80Q84 92 72 92Q0 92 -72 92Q-84 92 -84 80Q-84 11 -84 -58Q0 -58 84 -58Q0 -58 -84 -58Q-84 -62 -84 -66Q-84 -78 -72 -78z",
            IconShape::Heart => "M0 94Q-25 83 -43 70Q-62 56 -73 40Q-97 8 -94 -34Q-93 -62 -80 -75Q-68 -89 -44 -88Q-14 -86 0 -60Q14 -86 44 -88Q68 -89 81 -75Q93 -62 94 -34Q97 8 74 40Q50 72 0 94z",
            IconShape::Note => "M-74 -86Q0 -86 74 -86Q86 -86 86 -74Q86 -8 86 58Q72 72 58 86Q58 72 58 58Q72 58 86 58Q72 72 58 86Q-8 86 -74 86Q-86 86 -86 74Q-86 0 -86 -74Q-86 -86 -74 -86z",
            IconShape::Scroll => "M-70 -62Q-70 -23 -70 15Q-70 54 -70 92Q2 92 74 92Q74 15 74 -62Q1 -62 -73 -62Q-88 -62 -88 -77Q-88 -92 -73 -92Q0 -92 73 -92Q88 -92 88 -77Q88 -62 74 -62Q2 -62 -70 -62z",
            IconShape::Window => "M-74 -92Q0 -92 74 -92Q86 -92 86 -80Q86 -70 86 -60Q0 -60 -86 -60Q0 -60 86 -60Q86 8 86 76Q86 88 74 88Q0 88 -74 88Q-86 88 -86 76Q-86 -2 -86 -80Q-86 -92 -74 -92z",
            IconShape::Tv => "M-40 -96Q-20 -78 0 -60Q20 -78 40 -96Q20 -78 0 -60Q37 -60 74 -60Q86 -60 86 -48Q86 16 86 80Q86 92 74 92Q0 92 -74 92Q-86 92 -86 80Q-86 16 -86 -48Q-86 -60 -74 -60Q-37 -60 0 -60Q-20 -78 -40 -96z",
        }
    }
}

/// How shades other than the main one are coloured (`webui-icon`'s `shade`).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum ShadeMix {
    /// Every shade in the main colour (unless filled, which mixes as `Duo`).
    #[default]
    One,
    /// The others half way to the offset colour.
    Duo,
    /// The second a third of the way to the offset colour, the third two thirds.
    Tri,
}

/// Which way an icon is mirrored.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum IconFlip {
    #[default]
    None,
    /// Left to right.
    X,
    /// Top to bottom.
    Y,
    Both,
}

/// How an icon is drawn: `webui-icon`'s attributes, read from its piped form by `IconStyle::parse`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct IconStyle {
    /// The shape drawn behind it, when `backing`, `bordered` or `inverted` show one.
    pub shape: IconShape,
    /// The shape filled with the main colour faintly.
    pub backing: bool,
    /// The shape outlined in the main colour.
    pub bordered: bool,
    /// The shape filled with the main colour, the icon in the offset colour.
    pub inverted: bool,
    /// The icon's paths filled as well as stroked.
    pub fill: bool,
    pub shade: ShadeMix,
    /// Turned this many degrees clockwise.
    pub rotate: f32,
    pub flip: IconFlip,
    /// Lines this wide (Web UI's 10 when None; `thin` is 5, `thick` 15).
    pub stroke: Option<f32>,
    /// Crossed out with a slash.
    pub ban: bool,
    /// Lines with sharp corners: pointed joins and flat ends, not round.
    pub sharp: bool,
    /// A count shown at its top right.
    pub count: Option<String>,
    /// A named colour (`theme:info`) it's drawn in, for the caller to look up.
    pub theme: Option<String>,
}

/// An icon spec read: the icon's name and how it's drawn.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct IconSpec {
    pub name: String,
    pub style: IconStyle,
}

/// The name and shape in `name`, as `webui-icon` splits them: a shape first (`circle_check`) is
/// the standard and wins, else a shape last (`check_circle`), except for emoji names.
fn split_shape(name: &str) -> (&str, Option<IconShape>) {
    if let Some(first) = name.find('_').filter(|&i| i > 0)
        && let Some(shape) = IconShape::named(&name[..first])
    {
        return (&name[first + 1..], Some(shape));
    }
    if let Some(last) = name.rfind('_').filter(|&i| i > 0)
        && !name.starts_with("emoji-")
        && let Some(shape) = IconShape::named(&name[last + 1..])
    {
        return (&name[..last], Some(shape));
    }
    (name, None)
}

impl IconSpec {
    /// Reads `webui-icon`'s piped form: a name (perhaps with a shape at either end) and flags,
    /// each `name` or `name:value`, with `|` between. A flag that isn't known is passed over, as
    /// one with a value that isn't (`rotate:left`).
    pub fn parse(spec: &str) -> IconSpec {
        let mut parts = spec.split('|');
        let (name, shape) = split_shape(parts.next().unwrap_or("").trim());
        let mut style = IconStyle { shape: shape.unwrap_or_default(), ..IconStyle::default() };
        for flag in parts {
            let (key, value) = match flag.split_once(':') {
                Some((k, v)) => (k.trim(), Some(v.trim())),
                None => (flag.trim(), None),
            };
            // (`-name` takes one off, as it removes the attribute)
            let (key, on) = match key.strip_prefix('-') {
                Some(k) => (k, false),
                None => (key, true),
            };
            // An attribute set to "false" is still set, as HTML has it
            match key {
                "shape" => style.shape = value.and_then(IconShape::named).filter(|_| on).unwrap_or_default(),
                "backing" => style.backing = on,
                "bordered" | "border" => style.bordered = on,
                "inverted" => style.inverted = on,
                "fill" => style.fill = on,
                "shade" => {
                    style.shade = match value.filter(|_| on) {
                        Some("duo") => ShadeMix::Duo,
                        Some("tri") => ShadeMix::Tri,
                        _ => ShadeMix::One,
                    }
                }
                "rotate" => style.rotate = value.filter(|_| on).and_then(|v| v.parse::<f32>().ok()).filter(|v| v.is_finite()).unwrap_or(0.0),
                "flip" => {
                    style.flip = if !on {
                        IconFlip::None
                    } else {
                        match value.map(str::to_ascii_lowercase).as_deref() {
                            Some("false" | "none") => IconFlip::None,
                            Some("y" | "vertical") => IconFlip::Y,
                            Some("both" | "xy") => IconFlip::Both,
                            _ => IconFlip::X,
                        }
                    }
                }
                "stroke" => {
                    style.stroke = value.filter(|_| on).and_then(|v| match v {
                        "" => None,
                        "thin" => Some(5.0),
                        "thick" => Some(15.0),
                        // (`parseInt`: a number's whole part, 10 when it has none)
                        v => Some(leading_int(v).map_or(10.0, |n| n as f32)),
                    })
                }
                "ban" => style.ban = on,
                "sharp" => style.sharp = on,
                "count" => style.count = value.filter(|v| on && !v.is_empty()).map(str::to_string),
                "theme" => style.theme = value.filter(|v| on && !v.is_empty()).map(str::to_string),
                _ => {}
            }
        }
        IconSpec { name: name.to_string(), style }
    }
}

/// The whole number `v` starts with, as JavaScript's `parseInt` reads it.
fn leading_int(v: &str) -> Option<i64> {
    let v = v.trim_start();
    let digits = v.char_indices().take_while(|(i, c)| c.is_ascii_digit() || (*i == 0 && (*c == '-' || *c == '+'))).count();
    v[..digits].parse().ok()
}

/// `a` mixed with `b`: `a` this much (0 to 1), as CSS's `color-mix(in srgb, a p%, b)`.
pub fn mix(a: Color, b: Color, amount: f32) -> Color {
    let t = amount.clamp(0.0, 1.0);
    Color([0, 1, 2, 3].map(|i| a.0[i] * t + b.0[i] * (1.0 - t)))
}

/// The colours a styled icon is drawn in.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct IconColors {
    /// The icon (`--theme-color-offset`, or the text's colour).
    pub main: Color,
    /// What it's drawn on (`--theme-color`): shades and backings mix toward it, and an inverted
    /// icon is drawn in it.
    pub offset: Color,
    /// A count's background and text.
    pub count_bg: Color,
    pub count_text: Color,
}

/// Web UI's slash for `ban`.
const BAN: &str = "M-60 60Q-50 50 -50 50Q-35 35 -35 35Q-20 20 -20 20Q-10 10 -10 10Q-5 5 -5 5Q5 -5 5 -5Q10 -10 10 -10Q20 -20 20 -20Q35 -35 35 -35Q50 -50 50 -50Q60 -60 60 -60z";
/// How much smaller an icon is drawn inside a shape.
const GLYPH_SCALE: f32 = 0.62;

/// One piece of a styled icon: what to draw, in what colour.
#[derive(Clone, Debug, PartialEq)]
pub struct IconLayer {
    pub icon: Icon,
    pub color: Color,
}

impl IconStyle {
    /// Stands for the pieces `layers` makes of `glyph` in `colors`: everything they're made from.
    fn layers_key(&self, glyph: &Icon, colors: &IconColors) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        glyph.layers_key().hash(&mut h);
        (self.shape, self.backing, self.bordered, self.inverted, self.fill, self.shade, self.flip, self.ban, self.sharp).hash(&mut h);
        (self.rotate.to_bits(), self.stroke.map(f32::to_bits)).hash(&mut h);
        (colors.main.0.map(f32::to_bits), colors.offset.0.map(f32::to_bits)).hash(&mut h);
        h.finish()
    }

    /// Whether the shape behind shows.
    pub fn shows_shape(&self) -> bool {
        self.backing || self.bordered || self.inverted
    }

    /// `glyph` (a Web UI icon's paths) as the pieces `webui-icon` draws, back to front, in
    /// `colors`: the shape behind, each shade, and the slash. The count is drawn by
    /// `Ui::paint_styled_icon`.
    pub fn layers(&self, glyph: &Icon, colors: &IconColors) -> Vec<IconLayer> {
        let width = self.stroke.unwrap_or(10.0);
        // An inverted icon swaps its colours
        let (main, offset) = if self.inverted { (colors.offset, colors.main) } else { (colors.main, colors.offset) };
        let mut out = Vec::new();
        if self.shows_shape() {
            let fill = if self.inverted { Some(offset) } else if self.backing { Some(mix(main, offset, 0.2)) } else { None };
            // (The shape's own data is fixed, so it always reads)
            if let Some(fill) = fill
                && let Ok(shape) = Icon::from_path_data([-100.0, -100.0, 200.0, 200.0], &[self.shape.path_data()])
            {
                out.push(IconLayer { icon: shape, color: fill });
            }
            if self.bordered
                && let Ok(shape) = Icon::from_path_data([-100.0, -100.0, 200.0, 200.0], &[self.shape.path_data()])
            {
                out.push(IconLayer { icon: shape.filled(false).stroked(Some(width)), color: main });
            }
        }
        let (second, third) = match self.shade {
            ShadeMix::Tri => (mix(main, offset, 0.66), mix(main, offset, 0.33)),
            ShadeMix::Duo => (mix(main, offset, 0.5), mix(main, offset, 0.5)),
            ShadeMix::One if self.fill => (mix(main, offset, 0.5), mix(main, offset, 0.5)),
            ShadeMix::One => (main, main),
        };
        let scale = if self.shows_shape() { GLYPH_SCALE } else { 1.0 };
        let (fx, fy) = match self.flip {
            IconFlip::None => (false, false),
            IconFlip::X => (true, false),
            IconFlip::Y => (false, true),
            IconFlip::Both => (true, true),
        };
        let glyph = glyph.clone().default_stroke(width).filled(self.fill).transformed(scale, self.rotate, fx, fy);
        // (With ban, the slash cuts a gap through the icon, leaving the shape whole)
        let glyph = if self.ban { glyph.clone().cut(BAN, width * 3.5).unwrap_or(glyph) } else { glyph };
        // (Each path in its own shade's tone, in order, so one paints over another as it does in Web UI)
        for (shade, part) in glyph.shade_runs() {
            let color = match shade {
                Shade::Primary => main,
                Shade::Secondary => second,
                Shade::Tertiary => third,
            };
            out.push(IconLayer { icon: part, color });
        }
        if self.ban
            && let Ok(slash) = Icon::from_path_data([-100.0, -100.0, 200.0, 200.0], &[BAN])
        {
            out.push(IconLayer { icon: slash.filled(false).stroked(Some(width * 1.5)), color: main });
        }
        // (`sharp` is every path's, the shape's and the slash's too)
        if self.sharp {
            for layer in &mut out {
                layer.icon = layer.icon.clone().sharp(true);
            }
        }
        out
    }
}

impl Ui<'_> {
    /// `glyph` drawn in `rect` as `style` says, in `colors`: see `IconStyle::layers`. A count is
    /// drawn at its top right, as a small pill.
    pub fn paint_styled_icon(&mut self, glyph: &Icon, style: &IconStyle, rect: Rect, colors: &IconColors) {
        let key = style.layers_key(glyph, colors);
        let layers = match self.ctx.state::<LayerCache>(LAYER_CACHE).layers.get(&key) {
            Some(layers) => layers.clone(),
            None => {
                let layers = Arc::new(style.layers(glyph, colors));
                let cache = self.ctx.state::<LayerCache>(LAYER_CACHE);
                if cache.layers.len() >= LAYERS_KEPT {
                    cache.layers.clear();
                }
                cache.layers.insert(key, layers.clone());
                #[cfg(test)]
                {
                    cache.made += 1;
                }
                layers
            }
        };
        for layer in layers.iter() {
            self.paint_icon(&layer.icon, rect, layer.color);
        }
        if let Some(count) = &style.count {
            let text = match count.parse::<i64>() {
                Ok(n) if n > 0 => group_thousands(n),
                _ => count.clone(),
            };
            // (As Web UI's: an icon is 3ch tall, about 1.65 of its text's size, and its count is 0.6 of that text's
            // size, at least 1rem wide)
            let side = rect.width().min(rect.height());
            let em = side / 1.65;
            let size = (em * 0.6).max(7.0);
            let galley = self.layout_text(&text, size, None);
            let h = galley.size.y + 2.0;
            let w = (galley.size.x + 2.0 + h * 0.3).max(h).max(em);
            // (Its bottom at the icon's middle, its right a little past the icon's)
            let max = vec2(rect.max.x + side * 0.05, rect.center().y);
            let pill = Rect::from_min_max(max - vec2(w, h), max);
            self.paint_rect(pill, colors.count_bg, h / 2.0);
            let at = pill.center() - vec2(galley.size.x, galley.size.y) * 0.5;
            self.paint_galley(at, &galley, colors.count_text);
        }
    }
}

/// `n` with commas between thousands, as `toLocaleString` writes it in English.
fn group_thousands(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 { format!("-{out}") } else { out }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHECK: &str = "WEBUI-ICON-CHECK\nM-50 0L-10 40L50 -40\nbi|M0 0L10 10\ntri|20|M5 5L20 20";

    fn colors() -> IconColors {
        IconColors { main: Color::rgb(1.0, 0.0, 0.0), offset: Color::rgb(0.0, 0.0, 1.0), count_bg: Color::WHITE, count_text: Color::BLACK }
    }

    #[test]
    fn a_shape_at_either_end_of_the_name_is_read_first_one_winning() {
        assert_eq!(IconSpec::parse("circle_check").name, "check");
        assert_eq!(IconSpec::parse("circle_check").style.shape, IconShape::Circle);
        assert_eq!(IconSpec::parse("check_circle").style.shape, IconShape::Circle);
        // (shield_circle: the shape first is the standard)
        let s = IconSpec::parse("shield_circle");
        assert_eq!((s.name.as_str(), s.style.shape), ("circle", IconShape::Shield));
        // (Emoji names have underscores of their own)
        assert_eq!(IconSpec::parse("emoji-red_circle").name, "emoji-red_circle");
        assert_eq!(IconSpec::parse("file_tree").style.shape, IconShape::File);
        assert_eq!(IconSpec::parse("save").style, IconStyle::default());
    }

    #[test]
    fn flags_are_read_as_webui_icon_reads_its_attributes() {
        let s = IconSpec::parse("bell|backing|bordered|fill|shade:tri|rotate:90|flip:y|stroke:thick|ban|count:3|theme:info").style;
        assert!(s.backing && s.bordered && s.fill && s.ban);
        assert_eq!((s.shade, s.rotate, s.flip, s.stroke), (ShadeMix::Tri, 90.0, IconFlip::Y, Some(15.0)));
        assert_eq!((s.count.as_deref(), s.theme.as_deref()), (Some("3"), Some("info")));
        assert_eq!(IconSpec::parse("x|flip").style.flip, IconFlip::X);
        assert_eq!(IconSpec::parse("x|flip:both").style.flip, IconFlip::Both);
        assert_eq!(IconSpec::parse("x|stroke:thin").style.stroke, Some(5.0));
        assert_eq!(IconSpec::parse("x|stroke:12.7px").style.stroke, Some(12.0));
        assert_eq!(IconSpec::parse("x|stroke:wide").style.stroke, Some(10.0));
        assert!(IconSpec::parse("x|border").style.bordered);
        assert_eq!(IconSpec::parse("x|shape:octogon").style.shape, IconShape::Octo);
        assert_eq!(IconSpec::parse("x|rotate:left").style.rotate, 0.0);
        // (`-flag` takes it off again)
        assert!(!IconSpec::parse("x|fill|-fill").style.fill);
        assert_eq!(IconSpec::parse("x|unknown:1").style, IconStyle::default());
    }

    #[test]
    fn a_plain_icon_is_one_layer_a_shade_in_the_main_colour() {
        let glyph = Icon::from_webui(CHECK).unwrap();
        let layers = IconStyle::default().layers(&glyph, &colors());
        assert_eq!(layers.len(), 3);
        assert!(layers.iter().all(|l| l.color == colors().main));
        assert_eq!(layers.iter().map(|l| l.icon.path_count()).sum::<usize>(), 3);
    }

    #[test]
    fn shades_mix_toward_the_offset_colour() {
        let glyph = Icon::from_webui(CHECK).unwrap();
        let c = colors();
        let tri = IconStyle { shade: ShadeMix::Tri, ..IconStyle::default() }.layers(&glyph, &c);
        assert_eq!(tri.iter().map(|l| l.color).collect::<Vec<_>>(), vec![c.main, mix(c.main, c.offset, 0.66), mix(c.main, c.offset, 0.33)]);
        // (Filled, the others are half way, as with duo)
        let filled = IconStyle { fill: true, ..IconStyle::default() }.layers(&glyph, &c);
        assert_eq!(filled[1].color, mix(c.main, c.offset, 0.5));
        assert_eq!(mix(c.main, c.offset, 0.5), Color::rgb(0.5, 0.0, 0.5));
    }

    /// Web UI paints each path over those before it in its own shade's tone: a primary path after
    /// a secondary one is drawn after it, not with the first.
    #[test]
    fn each_path_is_drawn_in_its_shades_tone_in_its_order() {
        let glyph = Icon::from_webui("WEBUI-ICON-X\nM0 0L1 1\nbi|M0 0L2 2\nM0 0L3 3").unwrap();
        let c = colors();
        let layers = IconStyle { shade: ShadeMix::Duo, ..IconStyle::default() }.layers(&glyph, &c);
        let half = mix(c.main, c.offset, 0.5);
        assert_eq!(layers.iter().map(|l| (l.color, l.icon.path_count())).collect::<Vec<_>>(), vec![(c.main, 1), (half, 1), (c.main, 1)]);
    }

    #[test]
    fn sharp_is_read_and_given_to_every_layer() {
        let spec = IconSpec::parse("circle_x|bordered|ban|sharp");
        assert!(spec.style.sharp);
        assert!(!IconSpec::parse("x|sharp|-sharp").style.sharp);
        let glyph = Icon::from_webui("WEBUI-ICON-X\nM-50 -50L50 -50L50 50").unwrap();
        let sharp = spec.style.layers(&glyph, &colors());
        let round = IconStyle { sharp: false, ..spec.style.clone() }.layers(&glyph, &colors());
        assert_eq!(sharp.len(), round.len());
        for (s, r) in sharp.iter().zip(&round) {
            assert_eq!(s.icon, r.icon.clone().sharp(true));
        }
    }

    #[test]
    fn a_backing_is_a_faint_shape_behind_and_shrinks_the_icon() {
        let glyph = Icon::from_webui("WEBUI-ICON-X\nM-90 0L90 0").unwrap();
        let c = colors();
        let style = IconStyle { backing: true, bordered: true, shape: IconShape::Circle, ..IconStyle::default() };
        let layers = style.layers(&glyph, &c);
        assert_eq!(layers.iter().map(|l| l.color).collect::<Vec<_>>(), vec![mix(c.main, c.offset, 0.2), c.main, c.main]);
        // The line reaching across the whole box covers less of it when shrunk
        let across = |icon: &Icon| icon.rasterize(100)[50 * 100..51 * 100].iter().filter(|&&v| v > 128).count();
        let plain = IconStyle::default().layers(&glyph, &c);
        assert!(across(&layers[2].icon) < across(&plain[0].icon) * 3 / 4);
    }

    #[test]
    fn an_inverted_icon_swaps_its_colours_on_a_filled_shape() {
        let glyph = Icon::from_webui("WEBUI-ICON-X\nM-90 0L90 0").unwrap();
        let c = colors();
        let layers = IconStyle { inverted: true, ..IconStyle::default() }.layers(&glyph, &c);
        assert_eq!(layers.iter().map(|l| l.color).collect::<Vec<_>>(), vec![c.main, c.offset]);
    }

    #[test]
    fn a_ban_cuts_a_gap_through_the_icon_and_draws_its_slash() {
        // A line across the middle: the slash crosses it at the centre
        let glyph = Icon::from_webui("WEBUI-ICON-X\nM-90 0L90 0").unwrap();
        let layers = IconStyle { ban: true, ..IconStyle::default() }.layers(&glyph, &colors());
        assert_eq!(layers.len(), 2);
        let cut = layers[0].icon.rasterize(100);
        let plain = glyph.rasterize(100);
        assert!(plain[50 * 100 + 50] > 200 && cut[50 * 100 + 50] == 0, "the middle is cut away");
        assert!(cut[50 * 100 + 5] > 200, "the ends stay");
    }

    #[test]
    fn turning_and_flipping_move_the_icon_round_its_middle() {
        // A line from the middle to the right edge
        let glyph = Icon::from_webui("WEBUI-ICON-X\nM0 0L90 0").unwrap();
        let at = |icon: &Icon, x: usize, y: usize| icon.rasterize(100)[y * 100 + x];
        assert!(at(&glyph, 90, 50) > 200 && at(&glyph, 10, 50) == 0);
        let down = glyph.clone().transformed(1.0, 90.0, false, false);
        assert!(at(&down, 50, 90) > 200 && at(&down, 90, 50) == 0, "turned clockwise it points down");
        let left = glyph.clone().transformed(1.0, 0.0, true, false);
        assert!(at(&left, 10, 50) > 200 && at(&left, 90, 50) == 0, "flipped it points left");
        assert_ne!(down, glyph, "the look is part of what it is, for the atlas");
    }

    #[test]
    fn a_line_keeps_its_own_width_when_the_style_gives_one() {
        let glyph = Icon::from_webui(CHECK).unwrap();
        let thin = glyph.clone().default_stroke(5.0);
        // (Lines with no width take it; the tri line's 20 is its own)
        assert_ne!(thin, glyph);
        assert_eq!(thin.shade(Shade::Tertiary), glyph.shade(Shade::Tertiary));
        assert_eq!(glyph.shades(), vec![Shade::Primary, Shade::Secondary, Shade::Tertiary]);
    }

    /// An icon drawn frame after frame is cut into its pieces once; another style, colour or icon is cut
    /// for itself, and each is drawn as its own pieces say.
    #[test]
    fn a_styled_icon_drawn_every_frame_is_cut_into_its_pieces_once() {
        use crate::Harness;
        /// The icons to draw (the shaded one or the plain, its style, in blue or red), and how many pieces each was drawn as.
        type Drawn = (Vec<(bool, &'static str, bool)>, Vec<usize>);
        let check = Icon::from_webui(CHECK).unwrap();
        // (The same paths, in other shades: other pieces)
        let plain = Icon::from_webui("WEBUI-ICON-CHECK\nM-50 0L-10 40L50 -40\nM0 0L10 10\n20|M5 5L20 20").unwrap();
        let mut h = Harness::new_state(
            move |ui, s: &mut Drawn| {
                s.1.clear();
                for (shaded, spec, blue) in s.0.clone() {
                    let style = IconSpec::parse(spec).style;
                    let mut c = colors();
                    if blue {
                        c.main = Color::rgb(0.0, 0.0, 1.0);
                    }
                    let layer = ui.layer;
                    let before = ui.ctx().painter.target_len(layer);
                    let rect = Rect::from_min_size(vec2(0.0, 0.0), vec2(32.0, 32.0));
                    ui.paint_styled_icon(if shaded { &check } else { &plain }, &style, rect, &c);
                    s.1.push(ui.ctx().painter.target_len(layer) - before);
                }
            },
            (vec![(true, "x|shade:duo", false)], Vec::new()),
        );
        let made = |h: &mut Harness<Drawn>| h.ctx().state::<LayerCache>(LAYER_CACHE).made;
        h.steps(5);
        assert_eq!(made(&mut h), 1, "once, however many frames draw it");
        assert_eq!(h.state().1, vec![3], "a piece for each run of a shade");
        h.state_mut().0 = vec![(true, "x|shade:duo", false), (true, "circle_x|backing|bordered|ban", false), (true, "x|shade:duo", true), (false, "x|shade:duo", false)];
        h.steps(5);
        assert_eq!(made(&mut h), 4, "each style, colour and icon once");
        assert_eq!(h.state().1, vec![3, 6, 3, 1], "each drawn as its own pieces");
    }

    #[test]
    fn counts_are_grouped_by_thousands() {
        assert_eq!(group_thousands(1234567), "1,234,567");
        assert_eq!(group_thousands(12), "12");
        assert_eq!(leading_int("  42abc"), Some(42));
        assert_eq!(leading_int("abc"), None);
    }
}
