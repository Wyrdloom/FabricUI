//! Icons drawn from SVG path data, so Web UI's icons (`.webui` files: lines of path data,
//! stroked round) are drawn as they are. Each is rasterized once per pixel size into the glyph
//! atlas and drawn tinted, as text is.

use crate::access::Role;
use crate::context::{Context, CursorIcon, Id};
use crate::geom::{Color, Rect, Vec2, vec2};
use crate::paint::{Quad, TextureId, kind};
use crate::path::{PathError, Seg, clip_polygon, flatten, parse, stroke, stroke_sharp};
use crate::ui::{Response, Sense, Ui};
use fabric_font::{FillRule, Outline, Segment, rasterize_filled};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};

/// Web UI's icons are drawn in this box, stroked this wide.
const WEBUI_VIEWBOX: [f32; 4] = [-100.0, -100.0, 200.0, 200.0];
const WEBUI_STROKE: f32 = 10.0;
const IDENTITY: [f32; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// What drawing one icon at one size may take, however its file is made: points made from its
/// lines and curves, points of its strokes' outlines, and pixels rasterized (each path's fill and
/// the strokes are rasterized apart, each cut to the icon's square). An icon that needs more is
/// drawn as nothing; Web UI's own take a small part of each.
const MAX_POINTS: usize = 1 << 14;
const MAX_STROKE_POINTS: usize = 1 << 18;
const MAX_RASTER_PIXELS: u64 = 1 << 22;

/// The widest a stroke is drawn: one twice as wide as the view box's diagonal covers all of it
/// from any point in it.
fn widest_stroke(viewbox: [f32; 4]) -> f32 {
    2.0 * viewbox[2].hypot(viewbox[3])
}

/// The work one rasterizing took (see `MAX_POINTS`).
#[derive(Copy, Clone, Debug, Default, PartialEq)]
struct Work {
    points: usize,
    stroke_points: usize,
    raster_pixels: u64,
}

/// Why an icon couldn't be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IconError {
    /// Not a Web UI icon (its first line isn't `WEBUI-ICON-...`).
    NotWebUi,
    /// The view box is empty or not a number.
    BadViewBox,
    /// Path `path` (from 0) has bad data.
    BadPath { path: usize, error: PathError },
}

impl std::fmt::Display for IconError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            IconError::NotWebUi => write!(f, "not a Web UI icon"),
            IconError::BadViewBox => write!(f, "the view box is empty"),
            IconError::BadPath { path, error } => write!(f, "path {path}: {} at byte {}", error.reason, error.at),
        }
    }
}

impl std::error::Error for IconError {}

/// One path of an icon: its data as given, read, and how it's drawn.
#[derive(Clone, Debug, PartialEq)]
struct IconPath {
    d: String,
    segs: Vec<Seg>,
    fill: bool,
    /// Filled even-odd (SVG's `fill-rule="evenodd"`): a contour inside another is a hole
    /// whichever way it goes.
    even_odd: bool,
    /// Stroked this wide (in the view box's units), round.
    stroke: Option<f32>,
    /// Stroked with sharp corners (pointed joins, flat ends: Web UI's `sharp`, an SVG's
    /// `stroke-linejoin="miter"`) rather than round.
    sharp: bool,
    /// Its shade (a `.webui` line's `bi`/`duo` or `tri`), for `Icon::shade`.
    shade: Shade,
    /// Its width was its own (a `.webui` line's), which `Icon::default_stroke` leaves.
    own_width: bool,
    /// An SVG's own colours for its fill and its stroke (RGBA, not premultiplied), for
    /// `Icon::rasterize_rgba`; None where it gave none it reads (`currentColor`, a gradient),
    /// which takes the colour it's drawn in.
    fill_color: Option<[u8; 4]>,
    stroke_color: Option<[u8; 4]>,
}

/// Which of an icon's shades a path is drawn in: `webui-icon` draws `bi`/`duo` lines in its
/// secondary colour and `tri` lines in its tertiary one.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum Shade {
    #[default]
    Primary,
    Secondary,
    Tertiary,
}

/// What an SVG element's children take from it: its paint, stroke width and fill rule, and
/// whether it shows (none of it is SVG's `style`, which isn't read). Small and copied, whatever
/// the file's values hold: one is kept for every element open, so a long value in a deep file
/// can't be kept once for each.
#[derive(Clone, Copy, Debug)]
struct SvgStyle {
    /// `fill`, `stroke`: None when not said (filled, not stroked).
    fill: Option<Paint>,
    stroke: Option<Paint>,
    width: Option<f32>,
    even_odd: bool,
    /// `stroke-linejoin="miter"`: sharp corners.
    sharp: bool,
    /// `visibility="hidden"`: a child may show itself again with `visible`.
    hidden: bool,
    /// `fill-opacity` and `stroke-opacity` of 0.
    fill_clear: bool,
    stroke_clear: bool,
    /// `opacity` of 0 here or above: nothing inside shows.
    gone: bool,
    /// `fill-opacity` and `stroke-opacity` (1 when not said), and every `opacity` here and above
    /// multiplied, for the colours `Icon::rasterize_rgba` paints in.
    fill_alpha: f32,
    stroke_alpha: f32,
    alpha: f32,
}

/// An SVG colour (`#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`, `rgb()`/`rgba()`, or a common name),
/// RGBA; None for one it doesn't read (`currentColor`, `url(#gradient)`).
pub(crate) fn svg_color(v: &str) -> Option<[u8; 4]> {
    let v = v.trim().to_ascii_lowercase();
    if let Some(hex) = v.strip_prefix('#') {
        let digit = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
        let b = hex.as_bytes();
        let n: Option<Vec<u8>> = b.iter().map(|c| digit(*c)).collect();
        let n = n?;
        return match n.len() {
            3 | 4 => Some([n[0] * 17, n[1] * 17, n[2] * 17, if n.len() == 4 { n[3] * 17 } else { 255 }]),
            6 | 8 => Some([n[0] * 16 + n[1], n[2] * 16 + n[3], n[4] * 16 + n[5], if n.len() == 8 { n[6] * 16 + n[7] } else { 255 }]),
            _ => None,
        };
    }
    if let Some(inner) = v.strip_prefix("rgba(").or_else(|| v.strip_prefix("rgb(")).and_then(|r| r.strip_suffix(')')) {
        let parts: Vec<&str> = inner.split(|c: char| c == ',' || c == '/' || c.is_whitespace()).filter(|p| !p.is_empty()).collect();
        if parts.len() < 3 {
            return None;
        }
        let channel = |p: &str| -> Option<u8> {
            let x: f32 = match p.strip_suffix('%') {
                Some(pc) => pc.parse::<f32>().ok()? * 2.55,
                None => p.parse().ok()?,
            };
            Some(x.clamp(0.0, 255.0).round() as u8)
        };
        let alpha = match parts.get(3) {
            Some(a) => match a.strip_suffix('%') {
                Some(pc) => pc.parse::<f32>().ok()? / 100.0,
                None => a.parse::<f32>().ok()?,
            },
            None => 1.0,
        };
        return Some([channel(parts[0])?, channel(parts[1])?, channel(parts[2])?, (alpha.clamp(0.0, 1.0) * 255.0).round() as u8]);
    }
    let named = match v.as_str() {
        "black" => [0, 0, 0],
        "white" => [255, 255, 255],
        "red" => [255, 0, 0],
        "green" => [0, 128, 0],
        "lime" => [0, 255, 0],
        "blue" => [0, 0, 255],
        "yellow" => [255, 255, 0],
        "orange" => [255, 165, 0],
        "purple" => [128, 0, 128],
        "gray" | "grey" => [128, 128, 128],
        "silver" => [192, 192, 192],
        "navy" => [0, 0, 128],
        "teal" => [0, 128, 128],
        "maroon" => [128, 0, 0],
        "olive" => [128, 128, 0],
        "aqua" | "cyan" => [0, 255, 255],
        "fuchsia" | "magenta" => [255, 0, 255],
        _ => return None,
    };
    Some([named[0], named[1], named[2], 255])
}

impl Default for SvgStyle {
    fn default() -> Self {
        SvgStyle { fill: None, stroke: None, width: None, even_odd: false, sharp: false, hidden: false, fill_clear: false, stroke_clear: false, gone: false, fill_alpha: 1.0, stroke_alpha: 1.0, alpha: 1.0 }
    }
}

/// A `fill` or `stroke` as read: what it paints with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Paint {
    /// `none` or `transparent`: draws nothing.
    Nothing,
    /// A colour read (`svg_color`).
    Color([u8; 4]),
    /// A paint that isn't read (`currentColor`, a gradient): the colour it's drawn in.
    Unread,
}

impl Paint {
    fn read(v: &str) -> Paint {
        if matches!(v.trim(), "none" | "transparent") {
            return Paint::Nothing;
        }
        svg_color(v).map_or(Paint::Unread, Paint::Color)
    }
}

/// Property `name`'s value in a `style` attribute's declarations (`fill-rule: evenodd; fill: red`),
/// the last given winning, without `!important`.
fn style_property(style: &str, name: &str) -> Option<String> {
    style.split(';').filter_map(|d| d.split_once(':')).filter(|(k, _)| k.trim().eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().trim_end_matches("!important").trim().to_string()).next_back()
}

/// A number as an SVG attribute has it (`px` after it allowed).
fn svg_number(v: Option<String>) -> Option<f32> {
    v.and_then(|v| v.trim().trim_end_matches("px").parse::<f32>().ok())
}

impl SvgStyle {
    /// The style of an element, `tag`, inside this one.
    fn inside(&self, tag: &str) -> SvgStyle {
        // (A property in its `style` comes before the attribute of the same name, as CSS has it)
        let style = svg_attr(tag, "style");
        let attr = |n: &str| style.as_deref().and_then(|s| style_property(s, n)).or_else(|| svg_attr(tag, n));
        let mut s = *self;
        if let Some(f) = attr("fill") {
            s.fill = Some(Paint::read(&f));
        }
        if let Some(f) = attr("stroke") {
            s.stroke = Some(Paint::read(&f));
        }
        // (A width that isn't a number, or is less than none, is passed over, as SVG does,
        // 2026-12-03: NaN or a negative was taken)
        if let Some(w) = svg_number(attr("stroke-width")).filter(|w| w.is_finite() && *w >= 0.0) {
            s.width = Some(w);
        }
        match attr("fill-rule").as_deref().map(str::trim) {
            Some("evenodd") => s.even_odd = true,
            Some("nonzero") => s.even_odd = false,
            _ => {}
        }
        match attr("stroke-linejoin").as_deref().map(str::trim) {
            Some("miter" | "miter-clip") => s.sharp = true,
            Some("round" | "bevel" | "arcs") => s.sharp = false,
            _ => {}
        }
        match attr("visibility").as_deref().map(str::trim) {
            Some("hidden" | "collapse") => s.hidden = true,
            Some("visible") => s.hidden = false,
            _ => {}
        }
        let opacity = |n: &str| svg_number(attr(n).map(|v| v.trim().trim_end_matches('%').to_string())).filter(|o| !o.is_nan());
        if let Some(o) = opacity("fill-opacity") {
            s.fill_clear = o <= 0.0;
            s.fill_alpha = o;
        }
        if let Some(o) = opacity("stroke-opacity") {
            s.stroke_clear = o <= 0.0;
            s.stroke_alpha = o;
        }
        s.gone |= opacity("opacity").is_some_and(|o| o <= 0.0);
        if let Some(o) = opacity("opacity") {
            s.alpha *= o.clamp(0.0, 1.0);
        }
        s
    }
}

/// An icon from SVG path data in a view box, drawn in one colour (`Ui::icon`). Paths are
/// filled, stroked (round joins and caps), or both, as SVG draws them.
#[derive(Clone, Debug, PartialEq)]
pub struct Icon {
    viewbox: [f32; 4],
    paths: Vec<IconPath>,
    /// Where its paths are moved to (`a b c d e f`, as SVG's `matrix`), in the view box's units:
    /// strokes keep their width.
    transform: [f32; 6],
    /// Paths that cut it away where they cover (filled and stroked this wide), not moved by
    /// `transform`.
    cuts: Vec<(String, Vec<Seg>, f32)>,
    /// Stands for its look, for the atlas's cache.
    key: u64,
}

impl Icon {
    /// An icon of SVG paths (each a `d` attribute's data) in `viewbox` (min x, min y, width,
    /// height, as SVG's `viewBox`), filled as SVG fills a path with nothing else said
    /// (non-zero). `stroked` strokes them too.
    pub fn from_path_data(viewbox: [f32; 4], paths: &[&str]) -> Result<Icon, IconError> {
        if !(viewbox.iter().all(|v| v.is_finite()) && viewbox[2] > 0.0 && viewbox[3] > 0.0) {
            return Err(IconError::BadViewBox);
        }
        let paths = paths.iter().enumerate().map(|(i, d)| {
            let segs = parse(d).map_err(|error| IconError::BadPath { path: i, error })?;
            Ok(IconPath { d: d.to_string(), segs, fill: true, even_odd: false, stroke: None, shade: Shade::Primary, own_width: false, sharp: false, fill_color: None, stroke_color: None })
        }).collect::<Result<Vec<_>, IconError>>()?;
        Ok(Icon { viewbox, paths, transform: IDENTITY, cuts: Vec::new(), key: 0 }.keyed())
    }

    /// A Web UI icon as its `.webui` file has it (`cdn.myfi.ws/icons/{name}.webui`): a first line
    /// `WEBUI-ICON-{NAME}`, then a path a line, each perhaps after a shade (`bi`, `duo`, `tri`)
    /// and a stroke width, with `|` between (`bi|20|M0 0Q...`). Drawn as `webui-icon` draws it:
    /// stroked 10 wide (or its own width) in a 200-point box round the middle, not filled
    /// (`filled` fills it, as its `fill` attribute does). Shades are drawn in the one colour.
    pub fn from_webui(text: &str) -> Result<Icon, IconError> {
        let mut lines = text.lines();
        if !lines.next().is_some_and(|l| l.trim().starts_with("WEBUI-ICON-")) {
            return Err(IconError::NotWebUi);
        }
        let mut paths = Vec::new();
        for line in lines.map(str::trim).filter(|l| !l.is_empty()) {
            let mut parts: Vec<&str> = line.split('|').collect();
            let d = parts.pop().unwrap_or("");
            let own = parts.iter().filter_map(|p| p.trim().parse::<f32>().ok().filter(|w| w.is_finite() && *w >= 0.0)).next_back();
            let width = own.unwrap_or(WEBUI_STROKE).min(widest_stroke(WEBUI_VIEWBOX));
            // (The last shade named counts, as `webui-icon` reads it)
            let shade = parts.iter().filter_map(|p| match p.trim() {
                "bi" | "duo" => Some(Shade::Secondary),
                "tri" | "trio" => Some(Shade::Tertiary),
                _ => None,
            }).next_back().unwrap_or_default();
            let segs = parse(d).map_err(|error| IconError::BadPath { path: paths.len(), error })?;
            paths.push(IconPath { d: d.to_string(), segs, fill: false, even_odd: false, stroke: Some(width), shade, own_width: own.is_some(), sharp: false, fill_color: None, stroke_color: None });
        }
        Ok(Icon { viewbox: WEBUI_VIEWBOX, paths, transform: IDENTITY, cuts: Vec::new(), key: 0 }.keyed())
    }

    /// An SVG file's drawing as an icon in one colour: its `<path>`s, and its `<rect>`s,
    /// `<circle>`s, `<ellipse>`s, `<line>`s, `<polyline>`s and `<polygon>`s as paths, in its
    /// `viewBox` (or `0 0 width height`). Each is filled unless its `fill` (or the `<svg>`'s) is
    /// `none` or `transparent`, and stroked when its `stroke` is set and not either,
    /// `stroke-width` wide (1 when not said), filled by its `fill-rule`; each taken from the
    /// `<svg>` and the `<g>`s round it when it doesn't say. Shapes hidden (`display="none"`,
    /// `visibility="hidden"`, an `opacity` of 0, or `fill-opacity` and `stroke-opacity` of 0
    /// for those parts) draw nothing. Colours, gradients, transforms, text and styles aren't
    /// read: a preview of its shapes. `BadViewBox` when it has no `<svg>` with a size.
    pub fn from_svg(text: &str) -> Result<Icon, IconError> {
        // (Comments, CDATA and declarations draw nothing, whatever tags they hold)
        let text = &without_comments(text);
        let (root_at, root) = svg_tag(text, "svg").ok_or(IconError::BadViewBox)?;
        let number = svg_number;
        let viewbox = match svg_attr(root, "viewBox") {
            Some(v) => {
                // (Four numbers, each one: a field that isn't one is refused, not passed over)
                let fields: Vec<&str> = v.split(|c: char| c == ',' || c.is_whitespace()).filter(|p| !p.is_empty()).collect();
                let n: Vec<f32> = fields.iter().map(|p| p.parse()).collect::<Result<_, _>>().map_err(|_| IconError::BadViewBox)?;
                if n.len() != 4 {
                    return Err(IconError::BadViewBox);
                }
                [n[0], n[1], n[2], n[3]]
            }
            None => [0.0, 0.0, number(svg_attr(root, "width")).ok_or(IconError::BadViewBox)?, number(svg_attr(root, "height")).ok_or(IconError::BadViewBox)?],
        };
        if !(viewbox.iter().all(|v| v.is_finite()) && viewbox[2] > 0.0 && viewbox[3] > 0.0) {
            return Err(IconError::BadViewBox);
        }
        // What each open element gives what's inside it, the root's first (2026-12-03: a `<g>`'s
        // fill, stroke and widths weren't its shapes')
        let mut styles = vec![SvgStyle::default().inside(root)];
        let mut paths = Vec::new();
        // (A root not displayed draws nothing, as one inside it, 2026-12-03: it drew)
        if svg_attr(root, "display").is_some_and(|d| d.trim() == "none") {
            return Ok(Icon { viewbox, paths, transform: IDENTITY, cuts: Vec::new(), key: 0 }.keyed());
        }
        // Only what's inside the root, and not inside what draws nothing by itself (`<defs>`):
        // how many elements are open, and how deep the one skipped from started
        let mut at = root_at + root.len() + 2;
        let mut depth = 0usize;
        let mut skipping: Option<usize> = None;
        // (A self-closing root holds nothing: what follows it isn't its, 2026-12-03)
        let empty = root.trim_end().ends_with('/');
        while let Some(start) = text[at..].find('<').filter(|_| !empty) {
            let start = at + start;
            let Some(end) = tag_end(text, start) else { break };
            let tag = &text[start + 1..end];
            at = end + 1;
            if tag.starts_with('/') {
                // (The root's end)
                if depth == 0 {
                    break;
                }
                if skipping == Some(depth) {
                    skipping = None;
                }
                depth -= 1;
                styles.truncate(depth + 1);
                continue;
            }
            let opens = !tag.trim_end().ends_with('/');
            let name: String = tag.chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
            // (`display="none"` draws nothing inside either, 2026-12-03: it drew)
            let undisplayed = svg_attr(tag, "display").is_some_and(|d| d.trim() == "none");
            if skipping.is_some() || NOT_DRAWN.contains(&name.as_str()) || undisplayed {
                if opens {
                    depth += 1;
                    skipping.get_or_insert(depth);
                    styles.push(SvgStyle::default());
                }
                continue;
            }
            let style = styles.last().copied().unwrap_or_default().inside(tag);
            if opens {
                depth += 1;
                styles.push(style);
            }
            let attr = |n: &str| svg_attr(tag, n);
            let num = |n: &str| number(attr(n)).unwrap_or(0.0);
            let d = match name.as_str() {
                "path" => attr("d").unwrap_or_default(),
                // (A rect, circle or ellipse of no size draws nothing, stroked or not, as SVG
                // draws none: a rect 0 wide was a stroked line, 2026-12-03)
                "rect" if !(num("width") > 0.0 && num("height") > 0.0) => continue,
                "circle" if num("r") <= 0.0 || num("r").is_nan() => continue,
                "ellipse" if !(num("rx") > 0.0 && num("ry") > 0.0) => continue,
                "rect" => {
                    let (x, y, w, h) = (num("x"), num("y"), num("width"), num("height"));
                    // Rounded by `rx` and `ry`: one given is both, each at most half its side,
                    // and one that isn't a number of at least 0 is none (2026-12-03: corners
                    // were square; and a 0 given was taken as none, rounding by the other)
                    let radius = |n: &str| number(attr(n)).filter(|r| r.is_finite() && *r >= 0.0);
                    let (rx, ry) = match (radius("rx"), radius("ry")) {
                        (Some(a), Some(b)) => (a, b),
                        (Some(a), None) | (None, Some(a)) => (a, a),
                        (None, None) => (0.0, 0.0),
                    };
                    let (rx, ry) = (rx.min(w.abs() / 2.0), ry.min(h.abs() / 2.0));
                    if rx > 0.0 && ry > 0.0 {
                        let arc = |to_x: f32, to_y: f32| format!("A{rx} {ry} 0 0 1 {to_x} {to_y}");
                        format!(
                            "M{} {y}H{}{}V{}{}H{}{}V{}{}Z",
                            x + rx,
                            x + w - rx,
                            arc(x + w, y + ry),
                            y + h - ry,
                            arc(x + w - rx, y + h),
                            x + rx,
                            arc(x, y + h - ry),
                            y + ry,
                            arc(x + rx, y),
                        )
                    } else {
                        format!("M{x} {y}h{w}v{h}h{}z", -w)
                    }
                }
                "circle" => ellipse(num("cx"), num("cy"), num("r"), num("r")),
                "ellipse" => ellipse(num("cx"), num("cy"), num("rx"), num("ry")),
                "line" => format!("M{} {}L{} {}", num("x1"), num("y1"), num("x2"), num("y2")),
                "polyline" | "polygon" => {
                    let points = attr("points").unwrap_or_default();
                    let n: Vec<&str> = points.split(|c: char| c == ',' || c.is_whitespace()).filter(|p| !p.is_empty()).collect();
                    let mut d = String::new();
                    for (k, xy) in n.chunks(2).filter(|c| c.len() == 2).enumerate() {
                        d.push_str(&format!("{}{} {}", if k == 0 { 'M' } else { 'L' }, xy[0], xy[1]));
                    }
                    if name == "polygon" && !d.is_empty() {
                        d.push('z');
                    }
                    d
                }
                _ => continue,
            };
            if d.trim().is_empty() {
                continue;
            }
            // (An open polyline is filled as SVG fills it, as if closed; a line has nothing inside)
            let shows = !style.gone && !style.hidden;
            let fill = shows && !style.fill_clear && style.fill != Some(Paint::Nothing) && name != "line";
            let stroked = shows && !style.stroke_clear && style.stroke.is_some_and(|s| s != Paint::Nothing);
            let width = style.width.unwrap_or(1.0).min(widest_stroke(viewbox));
            let stroke = Some(width).filter(|w| stroked && *w > 0.0);
            // (Read only when it draws: a shape that draws nothing never refuses the icon,
            // 2026-12-03: a hidden one's bad path did, and the shapes shown went with it)
            if !fill && stroke.is_none() {
                continue;
            }
            let segs = parse(&d).map_err(|error| IconError::BadPath { path: paths.len(), error })?;
            // Its colours, as SVG paints them: a fill not given is black; each with its opacities
            let paint = |given: Option<Paint>, default: Option<[u8; 4]>, alpha: f32| {
                let base = match given {
                    Some(Paint::Color(c)) => Some(c),
                    Some(_) => None,
                    None => default,
                }?;
                Some([base[0], base[1], base[2], (f32::from(base[3]) * alpha.clamp(0.0, 1.0)).round() as u8])
            };
            let fill_color = paint(style.fill, Some([0, 0, 0, 255]), style.fill_alpha * style.alpha);
            let stroke_color = paint(style.stroke, None, style.stroke_alpha * style.alpha);
            paths.push(IconPath { d, segs, fill, even_odd: style.even_odd, stroke, sharp: style.sharp, shade: Shade::Primary, own_width: false, fill_color, stroke_color });
        }
        Ok(Icon { viewbox, paths, transform: IDENTITY, cuts: Vec::new(), key: 0 }.keyed())
    }

    /// Every path filled too (or not), as `webui-icon`'s `fill` attribute does.
    pub fn filled(mut self, on: bool) -> Icon {
        for p in &mut self.paths {
            p.fill = on;
        }
        self.keyed()
    }

    /// Every path stroked `width` wide (in the view box's units, round), or not stroked (None).
    pub fn stroked(mut self, width: Option<f32>) -> Icon {
        for p in &mut self.paths {
            p.stroke = width.filter(|w| *w > 0.0).map(|w| w.min(widest_stroke(self.viewbox)));
        }
        self.keyed()
    }

    /// Every path without a width of its own stroked `width` wide (a `.webui` line may give its
    /// own), as `webui-icon`'s `stroke` attribute does.
    pub fn default_stroke(mut self, width: f32) -> Icon {
        if !(width.is_finite() && width >= 0.0) {
            return self;
        }
        let width = width.min(widest_stroke(self.viewbox));
        for p in self.paths.iter_mut().filter(|p| !p.own_width && p.stroke.is_some()) {
            p.stroke = Some(width);
        }
        self.keyed()
    }

    /// Every path stroked with sharp corners (pointed joins, flat ends), or round, as
    /// `webui-icon`'s `sharp` attribute does.
    pub fn sharp(mut self, on: bool) -> Icon {
        for p in &mut self.paths {
            p.sharp = on;
        }
        self.keyed()
    }

    /// Its paths in runs of one shade, in their order: drawn one after another, each in its
    /// shade's colour, they paint over each other as `webui-icon`'s paths do, each in its own tone.
    pub fn shade_runs(&self) -> Vec<(Shade, Icon)> {
        let mut out: Vec<(Shade, Icon)> = Vec::new();
        let mut start = 0;
        for i in 1..=self.paths.len() {
            if i == self.paths.len() || self.paths[i].shade != self.paths[start].shade {
                // (Only the run's own paths are copied: copying the whole icon for each run was its paths times
                // its runs, for a file of many lines of alternating shades)
                let icon = Icon { viewbox: self.viewbox, paths: self.paths[start..i].to_vec(), transform: self.transform, cuts: self.cuts.clone(), key: 0 };
                out.push((self.paths[start].shade, icon.keyed()));
                start = i;
            }
        }
        out
    }

    /// Only its paths of `shade`, to draw each shade in its own colour.
    pub fn shade(&self, shade: Shade) -> Icon {
        let mut icon = self.clone();
        icon.paths.retain(|p| p.shade == shade);
        icon.keyed()
    }

    /// The shades it has paths in.
    pub fn shades(&self) -> Vec<Shade> {
        let mut out: Vec<Shade> = Vec::new();
        for p in &self.paths {
            if !out.contains(&p.shade) {
                out.push(p.shade);
            }
        }
        out
    }

    /// Scaled by `scale`, turned `degrees` clockwise, and mirrored left to right (`flip_x`) or
    /// top to bottom (`flip_y`), round the middle of its view box, after any moving it had:
    /// as `webui-icon` shrinks an icon inside a shape, and turns and flips it. Strokes keep
    /// their width.
    pub fn transformed(mut self, scale: f32, degrees: f32, flip_x: bool, flip_y: bool) -> Icon {
        if !(scale.is_finite() && degrees.is_finite()) {
            return self;
        }
        let [vx, vy, vw, vh] = self.viewbox;
        let (cx, cy) = (vx + vw / 2.0, vy + vh / 2.0);
        let (sin, cos) = degrees.to_radians().sin_cos();
        let (fx, fy) = (if flip_x { -scale } else { scale }, if flip_y { -scale } else { scale });
        // Mirror and scale, then turn: (x, y) -> R * S * (x - c) + c
        let (a, b, c, d) = (cos * fx, sin * fx, -sin * fy, cos * fy);
        let m = [a, b, c, d, cx - a * cx - c * cy, cy - b * cx - d * cy];
        self.transform = compose(m, self.transform);
        self.keyed()
    }

    /// Cut away where the path `d` covers it, filled and stroked `width` wide (in the view box's
    /// units), as `webui-icon` cuts a gap round its `ban` slash. Not moved by `transformed`.
    pub fn cut(mut self, d: &str, width: f32) -> Result<Icon, IconError> {
        let segs = parse(d).map_err(|error| IconError::BadPath { path: self.paths.len() + self.cuts.len(), error })?;
        let width = if width.is_finite() { width.clamp(0.0, widest_stroke(self.viewbox)) } else { 0.0 };
        self.cuts.push((d.to_string(), segs, width));
        Ok(self.keyed())
    }

    /// Its view box: min x, min y, width, height.
    pub fn viewbox(&self) -> [f32; 4] {
        self.viewbox
    }

    /// How many paths it has.
    pub fn path_count(&self) -> usize {
        self.paths.len()
    }

    fn keyed(mut self) -> Icon {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.viewbox.map(f32::to_bits).hash(&mut h);
        for p in &self.paths {
            (&p.d, p.fill, p.even_odd, p.stroke.map(f32::to_bits), p.sharp).hash(&mut h);
        }
        self.transform.map(f32::to_bits).hash(&mut h);
        for (d, _, w) in &self.cuts {
            (d, w.to_bits()).hash(&mut h);
        }
        self.key = h.finish();
        self
    }

    /// Stands for what `IconStyle::layers` makes of it: its look, and each path's shade and whether its
    /// width is its own (which its look leaves out, as they don't change what's rasterized).
    pub(super) fn layers_key(&self) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.key.hash(&mut h);
        for p in &self.paths {
            (p.shade, p.own_width).hash(&mut h);
        }
        h.finish()
    }

    /// Whether it has colours of its own (an SVG's fills and strokes), which `rasterize_rgba`
    /// paints, rather than being drawn in one.
    pub fn has_colors(&self) -> bool {
        self.paths.iter().any(|p| (p.fill && p.fill_color.is_some()) || (p.stroke.is_some() && p.stroke_color.is_some()))
    }

    /// Its picture in its own colours, `px` by `px` pixels (the view box fitted in, centered),
    /// RGBA, not premultiplied, rows from the top, as `Context::load_image` takes them: each
    /// path's fill, then its stroke, painted over what's below in its SVG colour, or in `tint`
    /// where it has none (a `.webui` icon's paths, `currentColor`). For a picture such as a
    /// project's logo, where `paint_icon` draws one colour. Only flat colours are painted, without
    /// transforms: `svg::rasterize` draws an SVG file in full as a browser does.
    pub fn rasterize_rgba(&self, px: u32, tint: crate::Color) -> Vec<u8> {
        let n = px as usize;
        let mut out = vec![0u8; n * n * 4];
        let tint = tint.0.map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8);
        for path in &self.paths {
            let parts = [(path.fill, None, path.fill_color), (path.stroke.is_some(), path.stroke, path.stroke_color)];
            for (on, stroke, color) in parts {
                if !on {
                    continue;
                }
                let one = IconPath { fill: stroke.is_none(), stroke, ..path.clone() };
                let mask = Icon { viewbox: self.viewbox, paths: vec![one], transform: self.transform, cuts: self.cuts.clone(), key: 0 }.rasterize(px);
                let [r, g, b, a] = color.unwrap_or(tint);
                for (i, &cover) in mask.iter().enumerate() {
                    let sa = f32::from(cover) / 255.0 * f32::from(a) / 255.0;
                    if sa <= 0.0 {
                        continue;
                    }
                    let d = &mut out[i * 4..i * 4 + 4];
                    let da = f32::from(d[3]) / 255.0;
                    let oa = sa + da * (1.0 - sa);
                    for (c, s) in d.iter_mut().take(3).zip([r, g, b]) {
                        *c = ((f32::from(s) * sa + f32::from(*c) * da * (1.0 - sa)) / oa).round() as u8;
                    }
                    d[3] = (oa * 255.0).round() as u8;
                }
            }
        }
        out
    }

    /// Its coverage, `px` by `px` pixels (the view box fitted in, centered), a byte a pixel,
    /// row by row from the top. Each path is drawn on its own, and the pieces together, as SVG
    /// paints one path over another in the same colour. Nothing, when it needs more work than
    /// `MAX_POINTS` and the others allow.
    pub(crate) fn rasterize(&self, px: u32) -> Vec<u8> {
        self.rasterize_counted(px).0
    }

    /// `rasterize`, and the work it took (as what it made: points, outline points, and pixels).
    fn rasterize_counted(&self, px: u32) -> (Vec<u8>, Work) {
        let n = px as usize;
        let mut out = vec![0u8; n * n];
        let mut work = Work::default();
        if px == 0 {
            return (out, work);
        }
        let [vx, vy, vw, vh] = self.viewbox;
        let s = px as f32 / vw.max(vh);
        let (ox, oy) = ((px as f32 - vw * s) * 0.5, (px as f32 - vh * s) * 0.5);
        // View box units (y down) to pixels with y up, as the rasterizer takes outlines
        let [ta, tb, tc, td, te, tf] = self.transform;
        let place = |p: Vec2| vec2((p.x - vx) * s + ox, px as f32 - ((p.y - vy) * s + oy));
        let map = |p: Vec2| place(vec2(ta * p.x + tc * p.y + te, tb * p.x + td * p.y + tf));
        let tolerance = 0.2;
        // Everything is cut to the icon's square and a pixel round it, so however far a path
        // reaches, what's rasterized is no larger than the icon
        let square = [-1.0, -1.0, px as f32 + 1.0, px as f32 + 1.0];
        let draw = |polys: &[Vec<Vec2>], rule: FillRule, out: &mut [u8], work: &mut Work| -> Option<()> {
            let mut o = Outline::default();
            let mut b = Rect::NOTHING;
            for poly in polys.iter().map(|p| clip_polygon(p, square)).filter(|p| p.len() > 2) {
                o.segments.push(Segment::MoveTo(poly[0].x, poly[0].y));
                o.segments.extend(poly[1..].iter().map(|q| Segment::LineTo(q.x, q.y)));
                o.segments.push(Segment::Close);
                for &q in &poly {
                    b = b.union(&Rect::from_min_max(q, q));
                }
            }
            if o.segments.is_empty() {
                return Some(());
            }
            // The pixels the rasterizer's mask takes (a column more than the outline's)
            let (w, h) = ((b.max.x.ceil() - b.min.x.floor()) as u64 + 1, (b.max.y.ceil() - b.min.y.floor()) as u64);
            if work.raster_pixels + w * h > MAX_RASTER_PIXELS {
                return None;
            }
            work.raster_pixels += w * h;
            let m = rasterize_filled(&o, 1.0, 0.0, rule);
            // The mask's row 0 is at `top` (y up): from the top of the icon, that's px - top
            for row in 0..m.height as i32 {
                let y = px as i32 - m.top + row;
                if !(0..px as i32).contains(&y) {
                    continue;
                }
                for col in 0..m.width as i32 {
                    let x = m.left + col;
                    if (0..px as i32).contains(&x) {
                        let v = m.data[(row * m.width as i32 + col) as usize];
                        let o = &mut out[y as usize * n + x as usize];
                        *o = (*o).max(v);
                    }
                }
            }
            Some(())
        };
        let (mut points, mut stroke_points) = (MAX_POINTS, MAX_STROKE_POINTS);
        let drawn = (|| {
            let mut strokes = Vec::new();
            for p in &self.paths {
                let lines = flatten(&p.segs, map, tolerance, &mut points)?;
                work.points += lines.iter().map(|l| l.points.len()).sum::<usize>();
                if p.fill {
                    let rule = if p.even_odd { FillRule::EvenOdd } else { FillRule::NonZero };
                    draw(&lines.iter().map(|l| l.points.clone()).collect::<Vec<_>>(), rule, &mut out, &mut work)?;
                }
                if let Some(w) = p.stroke {
                    let made = if p.sharp { stroke_sharp(&lines, w * s, &mut stroke_points)? } else { stroke(&lines, w * s, tolerance, &mut stroke_points)? };
                    work.stroke_points += made.iter().map(Vec::len).sum::<usize>();
                    strokes.extend(made);
                }
            }
            // (Every stroke at once: its pieces all turn the same way, so they add up)
            draw(&strokes, FillRule::NonZero, &mut out, &mut work)?;
            if self.cuts.is_empty() {
                return Some(());
            }
            // What's cut away: drawn the same way, then taken out of what was drawn
            let mut cut = vec![0u8; n * n];
            let mut strokes = Vec::new();
            for (_, segs, w) in &self.cuts {
                let lines = flatten(segs, place, tolerance, &mut points)?;
                work.points += lines.iter().map(|l| l.points.len()).sum::<usize>();
                draw(&lines.iter().map(|l| l.points.clone()).collect::<Vec<_>>(), FillRule::NonZero, &mut cut, &mut work)?;
                if *w > 0.0 {
                    let made = stroke(&lines, w * s, tolerance, &mut stroke_points)?;
                    work.stroke_points += made.iter().map(Vec::len).sum::<usize>();
                    strokes.extend(made);
                }
            }
            draw(&strokes, FillRule::NonZero, &mut cut, &mut work)?;
            for (o, c) in out.iter_mut().zip(cut) {
                *o = ((*o as u32 * (255 - c as u32) + 127) / 255) as u8;
            }
            Some(())
        })();
        if drawn.is_none() {
            out.fill(0);
        }
        (out, work)
    }
}

/// Where an icon is in the atlas (None: the atlas had no room), and as of which of its resets.
type Placed = (Option<[u32; 4]>, u32);

/// Icons in the atlas: by icon and pixel size.
#[derive(Default)]
pub(crate) struct IconCache {
    placed: HashMap<(u64, u32), Placed>,
    /// The atlas `placed` is in (`Atlas::id`): fonts put in place of the context's have an atlas
    /// of their own, counting its resets from 0 again, and none of these places is in it.
    atlas: u64,
    /// How many it holds before those placed before the atlas last started again are dropped
    /// (at least `CACHE_MAX`).
    limit: usize,
    /// How many icons were rasterized (for tests that it's once each).
    #[cfg(test)]
    rasterized: usize,
}

const ICON_CACHE: Id = Id(0x00fa_b51c_1c07_0001);
/// Icons kept before those no longer in the atlas are dropped. Those in it are all kept: each
/// takes room in the atlas, which holds only so many before it starts again.
const CACHE_MAX: usize = 1024;

impl Context {
    /// Where `icon` at `px` pixels is in the glyph atlas, rasterized into it the first time. None
    /// when the atlas has no room for it: it's tried again once the atlas starts again.
    fn icon_in_atlas(&mut self, icon: &Icon, px: u32) -> Option<[u32; 4]> {
        let (atlas, resets) = (self.fonts.atlas().id(), self.fonts.atlas().resets());
        let cache = self.state::<IconCache>(ICON_CACHE);
        if cache.atlas != atlas {
            cache.placed.clear();
            cache.atlas = atlas;
        }
        if let Some(&(at, r)) = cache.placed.get(&(icon.key, px))
            && r == resets
        {
            return at;
        }
        if cache.placed.len() >= cache.limit.max(CACHE_MAX) {
            cache.placed.retain(|_, &mut (_, r)| r == resets);
            cache.limit = (cache.placed.len() * 2).max(CACHE_MAX);
        }
        // (A full atlas takes nothing more this frame: it isn't rasterized for nothing)
        if self.fonts.atlas_full() {
            return None;
        }
        let rgba: Vec<u8> = icon.rasterize(px).into_iter().flat_map(|a| [255, 255, 255, a]).collect();
        let at = self.fonts.add_image(px, px, &rgba);
        let resets = self.fonts.atlas().resets();
        let cache = self.state::<IconCache>(ICON_CACHE);
        cache.placed.insert((icon.key, px), (at, resets));
        #[cfg(test)]
        {
            cache.rasterized += 1;
        }
        at
    }
}

impl Ui<'_> {
    /// Draws `icon` filling `rect` (square: the view box fitted in), in `color`, at whole pixels.
    pub fn paint_icon(&mut self, icon: &Icon, rect: Rect, color: Color) {
        let ppp = self.ctx.pixels_per_point();
        // (Rasterized at most 512 pixels a side, and drawn at the size asked, scaled: 2026-12-03,
        // a larger one was drawn 512 pixels)
        let want = (rect.width().min(rect.height()) * ppp).round().max(1.0);
        let px = want.min(512.0) as u32;
        let Some(at) = self.ctx.icon_in_atlas(icon, px) else { return };
        let side = want / ppp;
        // (Snapped to a pixel, so the icon's pixels land on the screen's)
        let min = rect.center() - vec2(side, side) * 0.5;
        let min = vec2((min.x * ppp).round() / ppp, (min.y * ppp).round() / ppp);
        let r = Rect::from_min_size(min, vec2(side, side));
        self.ctx.painter.quad(self.layer, self.clip, TextureId::FONT, Quad {
            rect: [r.min.x, r.min.y, r.max.x, r.max.y],
            uv: [at[0] as f32, at[1] as f32, at[2] as f32, at[3] as f32],
            color: color.0,
            kind: kind::GLYPH,
            ..Default::default()
        });
    }

    fn icon_widget(&mut self, icon: &Icon, size: f32, color: Color, label: &str) -> Response {
        let rect = self.allocate(vec2(size, size));
        self.paint_icon(icon, rect, color);
        let id = self.next_id();
        let r = self.interact(rect, id, Sense::HOVER);
        self.access(&r, Role::Image, label);
        r
    }

    /// `icon`, `size` points square, in the text colour: decoration, which a screen reader
    /// passes over (an image with no label). One that means something on its own takes
    /// `icon_labeled`.
    pub fn icon(&mut self, icon: &Icon, size: f32) -> Response {
        let c = self.theme().text;
        self.icon_widget(icon, size, c, "")
    }

    /// `icon` in `color`.
    pub fn icon_colored(&mut self, icon: &Icon, size: f32, color: Color) -> Response {
        self.icon_widget(icon, size, color, "")
    }

    /// `icon` that means something on its own (a status shown only as an icon): an image a
    /// screen reader reads as `label`.
    pub fn icon_labeled(&mut self, icon: &Icon, size: f32, label: &str) -> Response {
        let c = self.theme().text;
        self.icon_widget(icon, size, c, label)
    }

    /// A button showing only `icon`, as a row is tall: a screen reader reads it as a button
    /// named `label` (give it a `tooltip` too, for those who see it).
    pub fn icon_button(&mut self, icon: &Icon, label: &str) -> Response {
        let theme = self.theme().clone();
        let h = theme.row_height;
        let rect = self.allocate(vec2(h, h));
        let id = self.next_id();
        let r = self.interact(rect, id, Sense::CLICK);
        let v = self.visuals_for(&theme.button, &r);
        self.paint_rect(rect, v.bg, theme.radius);
        self.paint_stroke(rect, v.border, theme.radius, 1.0);
        let pad = (h * 0.2).round();
        self.paint_icon(icon, rect.expand(-pad), v.text);
        if r.hovered && r.enabled {
            self.set_cursor_icon(CursorIcon::PointingHand);
        }
        self.access(&r, Role::Button, label);
        r
    }
}

/// `outer` after `inner`, as SVG matrices (`a b c d e f`).
fn compose(outer: [f32; 6], inner: [f32; 6]) -> [f32; 6] {
    let [a, b, c, d, e, f] = outer;
    let [p, q, r, s, t, u] = inner;
    [a * p + c * q, b * p + d * q, a * r + c * s, b * r + d * s, a * t + c * u + e, b * t + d * u + f]
}

/// An ellipse as path data: two arcs.
fn ellipse(cx: f32, cy: f32, rx: f32, ry: f32) -> String {
    format!("M{} {cy}A{rx} {ry} 0 1 0 {} {cy}A{rx} {ry} 0 1 0 {} {cy}z", cx - rx, cx + rx, cx - rx)
}

/// Elements that draw nothing where they are: what's in them is drawn only when used from
/// elsewhere, or isn't a shape.
const NOT_DRAWN: [&str; 15] = ["defs", "clipPath", "mask", "symbol", "pattern", "marker", "linearGradient", "radialGradient", "filter", "title", "desc", "metadata", "style", "script", "foreignObject"];

/// `text` with its comments, CDATA sections and declarations (`<!DOCTYPE>`, `<?xml?>`) as
/// spaces, so the tags they hold are never read.
fn without_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let tail = &rest[start..];
        let end = if tail.starts_with("<!--") {
            tail.find("-->").map(|e| e + 3)
        } else if tail.starts_with("<![CDATA[") {
            tail.find("]]>").map(|e| e + 3)
        } else if tail.starts_with("<!") || tail.starts_with("<?") {
            tag_end(tail, 0).map(|e| e + 1)
        } else {
            out.push('<');
            rest = &tail[1..];
            continue;
        };
        let end = end.unwrap_or(tail.len());
        out.extend(std::iter::repeat_n(' ', end));
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

/// The first `<name ...>` tag in `text`: where its inside starts, less one (its `<`), and its
/// inside (its name and attributes).
fn svg_tag<'a>(text: &'a str, name: &str) -> Option<(usize, &'a str)> {
    let mut at = 0;
    while let Some(start) = text[at..].find('<') {
        let start = at + start + 1;
        let end = tag_end(text, start)?;
        let tag = &text[start..end];
        if tag.starts_with(name) && tag[name.len()..].starts_with(|c: char| c.is_whitespace() || c == '/') || tag == name {
            return Some((start - 1, tag));
        }
        at = end;
    }
    None
}

/// Where the tag starting at byte `from` of `text` (its `<`, or inside it) ends: its `>`,
/// passing over any inside a quoted value.
pub(crate) fn tag_end(text: &str, from: usize) -> Option<usize> {
    let mut quote = None;
    for (at, c) in text[from..].char_indices() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == '>' => return Some(from + at),
            None => {}
        }
    }
    None
}

/// Attribute `name`'s value in a tag's inside (its name, then attributes), quoted with `"` or
/// `'`: read attribute by attribute, so a name inside another's value is never taken for one.
fn svg_attr(tag: &str, name: &str) -> Option<String> {
    // (Past the element's name)
    let mut rest = tag.trim_start_matches(|c: char| !c.is_whitespace() && c != '/');
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == '/');
        if rest.is_empty() {
            return None;
        }
        let key_end = rest.find(|c: char| c == '=' || c.is_whitespace() || c == '/').unwrap_or(rest.len());
        let key = &rest[..key_end];
        rest = rest[key_end..].trim_start();
        let Some(after) = rest.strip_prefix('=') else { continue };
        let after = after.trim_start();
        let value = match after.chars().next() {
            Some(q @ ('"' | '\'')) => {
                let end = after[1..].find(q)?;
                rest = &after[end + 2..];
                &after[1..1 + end]
            }
            // (Unquoted: up to a space)
            _ => {
                let end = after.find(char::is_whitespace).unwrap_or(after.len());
                rest = &after[end..];
                &after[..end]
            }
        };
        if key == name {
            return Some(value.to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn svg_colours_are_read_as_svg_writes_them() {
        assert_eq!(svg_color("#0f766e"), Some([0x0f, 0x76, 0x6e, 255]));
        assert_eq!(svg_color("#FFF"), Some([255, 255, 255, 255]));
        assert_eq!(svg_color("#11223380"), Some([0x11, 0x22, 0x33, 0x80]));
        assert_eq!(svg_color("rgb(10, 20, 30)"), Some([10, 20, 30, 255]));
        assert_eq!(svg_color("rgba(255,0,0,0.5)"), Some([255, 0, 0, 128]));
        assert_eq!(svg_color(" White "), Some([255, 255, 255, 255]));
        assert_eq!((svg_color("currentColor"), svg_color("url(#g)"), svg_color("#12")), (None, None, None));
    }

    /// A logo's shapes keep their own colours: a teal square under a white stroke and a
    /// half-clear yellow dot, and a shape with no fill given is black, as SVG paints them.
    #[test]
    fn a_coloured_svg_is_painted_in_its_own_colours() {
        let icon = Icon::from_svg(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><rect width="64" height="64" fill="#0f766e"/><path d="M8 32H56" stroke="#fff" stroke-width="8" fill="none"/><circle cx="32" cy="52" r="6" fill="#fbbf24" fill-opacity=".5"/><rect x="0" y="0" width="8" height="8"/></svg>"##,
        )
        .unwrap();
        assert!(icon.has_colors());
        let px = 64usize;
        let rgba = icon.rasterize_rgba(px as u32, crate::Color::rgb(1.0, 0.0, 0.0));
        let at = |x: usize, y: usize| -> [u8; 4] { rgba[(y * px + x) * 4..(y * px + x) * 4 + 4].try_into().unwrap() };
        assert_eq!(at(32, 12), [0x0f, 0x76, 0x6e, 255], "the square");
        assert_eq!(at(32, 32), [255, 255, 255, 255], "the stroke over it");
        let dot = at(32, 52);
        assert_eq!(dot[3], 255, "half-clear yellow over teal is opaque");
        assert!(dot[0] > 0x80 && dot[0] < 0xfb && dot[2] > 0x24 && dot[2] < 0x6e, "yellow mixed with teal: {dot:?}");
        assert_eq!(at(3, 3), [0, 0, 0, 255], "no fill given is black");
        // A .webui icon has no colours of its own: drawn in the tint
        let plain = Icon::from_path_data([0.0, 0.0, 10.0, 10.0], &["M0 0H10V10H0Z"]).unwrap();
        assert!(!plain.has_colors());
        assert_eq!(plain.rasterize_rgba(10, crate::Color::rgb(0.0, 0.0, 1.0))[(5 * 10 + 5) * 4..(5 * 10 + 5) * 4 + 4], [0, 0, 255, 255]);
    }
    use crate::harness::Harness;

    /// A filled polyline (2026-12-03) was never filled, so drew nothing without a stroke.
    #[test]
    fn a_filled_polyline_is_filled_as_if_closed() {
        let icon = Icon::from_svg(r#"<svg viewBox="0 0 10 10"><polyline points="1,1 9,1 5,9" fill="black"/></svg>"#).unwrap();
        let cov = icon.rasterize(10);
        assert!(at(&cov, 10, 5, 3) > 128, "inside the triangle");
        let open = Icon::from_svg(r#"<svg viewBox="0 0 10 10"><polyline points="1,1 9,1 5,9" fill="none" stroke="black"/></svg>"#).unwrap();
        assert_eq!(at(&open.rasterize(10), 10, 5, 3), 0, "stroked only: open, nothing inside");
    }

    /// A `>` in a quoted value (2026-12-03) ended the tag there, and a name inside another
    /// attribute's value was taken for the attribute: the shape was lost.
    #[test]
    fn quoted_values_holding_tag_ends_or_attribute_names_are_read_as_values() {
        let svg = r#"<svg viewBox="0 0 2 2"><path aria-label="a > b d='M9 9'" d="M0 0L1 1"/></svg>"#;
        let icon = Icon::from_svg(svg).unwrap();
        assert_eq!(icon.paths.iter().map(|p| p.d.as_str()).collect::<Vec<_>>(), vec!["M0 0L1 1"]);
    }

    /// Shapes in `<defs>` and in comments (2026-12-03) were drawn, or made the file fail.
    #[test]
    fn an_svgs_definitions_comments_and_whats_outside_it_draw_nothing() {
        let svg = r#"<?xml version="1.0"?><!-- <svg viewBox="0 0 1 1"> -->
<svg viewBox="0 0 24 24">
  <!-- <path d="M0 0 Q"/> a broken path in a comment -->
  <defs><clipPath id="c"><rect width="4" height="4"/></clipPath><path id="p" d="M1 1h2"/></defs>
  <g><path d="M4 4L20 20"/></g>
  <title>Not a shape</title>
</svg>
<path d="M9 9h1"/>"#;
        let icon = Icon::from_svg(svg).unwrap();
        assert_eq!(icon.viewbox(), [0.0, 0.0, 24.0, 24.0]);
        assert_eq!(icon.paths.iter().map(|p| p.d.as_str()).collect::<Vec<_>>(), vec!["M4 4L20 20"]);
    }

    #[test]
    fn an_svg_files_shapes_are_read_with_its_view_box_fill_and_stroke() {
        let svg = r#"<?xml version="1.0"?>
<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
  <path id="x" d="M4 4L20 20"/>
  <rect x="2" y="2" width="8" height="6" fill="black" stroke="none"/>
  <circle cx="12" cy="12" r="5"/>
  <polygon points="1,1 5,1 3,4"/>
  <text>ignored</text>
</svg>"#;
        let icon = Icon::from_svg(svg).unwrap();
        assert_eq!(icon.viewbox(), [0.0, 0.0, 24.0, 24.0]);
        assert_eq!(icon.path_count(), 4);
        let looks: Vec<(bool, Option<f32>)> = icon.paths.iter().map(|p| (p.fill, p.stroke)).collect();
        assert_eq!(looks, vec![(false, Some(2.0)), (true, None), (false, Some(2.0)), (false, Some(2.0))]);
        let sized = Icon::from_svg(r#"<svg width="10px" height="20"><path d="M0 0h10v20z"/></svg>"#).unwrap();
        assert_eq!(sized.viewbox(), [0.0, 0.0, 10.0, 20.0]);
        assert_eq!(Icon::from_svg("<html></html>"), Err(IconError::BadViewBox));
        assert!(matches!(Icon::from_svg(r#"<svg viewBox="0 0 1 1"><path d="M0 0 Q"/></svg>"#), Err(IconError::BadPath { path: 0, .. })));
    }

    const PLUG: &str = "WEBUI-ICON-PLUG
M-30 -26Q-22 -26 -15 -26Q-7 -26 0 -26Q15 -26 30 -26Q40 -26 40 -16Q40 -2 40 12Q40 22 30 22Q15 22 0 22Q-15 22 -30 22Q-40 22 -40 12Q-40 -2 -40 -16Q-40 -26 -30 -26z
bi|M-18 -26Q-18 -28 -18 -31Q-18 -36 -18 -41Q-18 -51 -18 -66Q-18 -51 -18 -26z
bi|M18 -26Q18 -28 18 -31Q18 -36 18 -41Q18 -51 18 -66Q18 -51 18 -26z
bi|20|M0 22Q0 28 -1 33Q-4 42 -18 54Q-34 66 -34 70Q-34 66 -18 54Q-4 42 0 22z
";

    fn at(cov: &[u8], px: u32, x: u32, y: u32) -> u8 {
        cov[(y * px + x) as usize]
    }

    #[test]
    fn a_web_ui_icon_is_read_as_its_file_has_it() {
        let icon = Icon::from_webui(PLUG).unwrap();
        assert_eq!(icon.path_count(), 4);
        assert_eq!(icon.viewbox(), [-100.0, -100.0, 200.0, 200.0]);
        assert_eq!(icon.paths[0].stroke, Some(10.0));
        assert_eq!(icon.paths[3].stroke, Some(20.0), "its own width");
        assert!(!icon.paths[0].fill);
        assert_eq!(Icon::from_webui("M0 0L1 1"), Err(IconError::NotWebUi));
        assert!(matches!(Icon::from_webui("WEBUI-ICON-X\nM0 0\nM0 0 Q"), Err(IconError::BadPath { path: 1, .. })));
        // Each look is cached apart
        assert_ne!(icon.key, icon.clone().filled(true).key);
    }

    #[test]
    fn a_stroked_outline_covers_its_line_and_not_its_middle_until_filled() {
        // The plug's body: a rounded box from (-40,-26) to (40,22), at 100 pixels (2 units a pixel)
        let icon = Icon::from_webui(PLUG).unwrap();
        let px = 100;
        let cov = icon.rasterize(px);
        // Its left side, x -40 (pixel 30), and its middle, inside the box
        assert!(at(&cov, px, 30, 48) > 200, "on the line: {}", at(&cov, px, 30, 48));
        assert_eq!(at(&cov, px, 40, 48), 0, "inside it");
        assert_eq!(at(&cov, px, 2, 2), 0, "the corner, where nothing is");
        let filled = icon.filled(true).rasterize(px);
        assert!(at(&filled, px, 40, 48) > 200);
    }

    #[test]
    fn a_filled_path_with_a_hole_leaves_the_hole_empty() {
        // A square with a square hole wound the other way, as fonts and SVG make them
        let icon = Icon::from_path_data([0.0, 0.0, 10.0, 10.0], &["M1 1H9V9H1z M3 3V7H7V3z"]).unwrap();
        let cov = icon.rasterize(10);
        assert_eq!((at(&cov, 10, 1, 1), at(&cov, 10, 5, 5), at(&cov, 10, 8, 8)), (255, 0, 255));
        // The view box's y goes down: the top-left pixel is the box's top left
        let corner = Icon::from_path_data([0.0, 0.0, 10.0, 10.0], &["M0 0H2V2H0z"]).unwrap().rasterize(10);
        assert_eq!((at(&corner, 10, 0, 0), at(&corner, 10, 0, 9)), (255, 0));
        assert_eq!(Icon::from_path_data([0.0, 0.0, 0.0, 10.0], &[]), Err(IconError::BadViewBox));
    }

    /// A path whose `style` asks for the even-odd rule leaves a hole wound either way, and a
    /// `style` property wins over the attribute of the same name.
    #[test]
    fn an_svg_paths_style_is_read_before_its_attributes() {
        // The hole wound the same way as the square: only even-odd leaves it empty
        let svg = |attrs: &str| format!(r#"<svg viewBox="0 0 10 10"><path {attrs} d="M1 1H9V9H1z M3 3H7V7H3z"/></svg>"#);
        let cov = |attrs: &str| Icon::from_svg(&svg(attrs)).unwrap().rasterize(10);
        assert_eq!(at(&cov(""), 10, 5, 5), 255, "non-zero fills it");
        assert_eq!(at(&cov(r#"style="fill-rule: evenodd""#), 10, 5, 5), 0);
        assert_eq!(at(&cov(r#"fill-rule="evenodd" style="stroke:none;fill-rule:nonzero !important""#), 10, 5, 5), 255, "the style wins");
        assert_eq!(at(&cov(r#"style="fill:none""#), 10, 2, 2), 0, "its fill from the style too");
    }

    /// Sharp lines meet in a point at a corner and end flat; round ones round both off.
    #[test]
    fn a_sharp_icon_has_pointed_corners_and_flat_ends() {
        let icon = Icon::from_webui("WEBUI-ICON-L\n20|M-50 -50L50 -50L50 50").unwrap();
        let px = 100;
        // (Two units a pixel, the box's middle at pixel 50.) The corner's outside, near (60, -60)
        // where the sides' edges meet, and before the start, at x -55
        let (corner, before) = ((79, 21), (22, 25));
        let round = icon.rasterize(px);
        let sharp = icon.clone().sharp(true).rasterize(px);
        assert!(at(&sharp, px, corner.0, corner.1) > 200, "pointed: {}", at(&sharp, px, corner.0, corner.1));
        assert!(at(&round, px, corner.0, corner.1) < 60, "rounded: {}", at(&round, px, corner.0, corner.1));
        assert!(at(&round, px, before.0, before.1) > 200, "a round end reaches past its start");
        assert_eq!(at(&sharp, px, before.0, before.1), 0, "a flat end doesn't");
        assert_ne!(icon.key, icon.clone().sharp(true).key, "cached apart");
        // An SVG's miter joins are sharp
        let svg = Icon::from_svg(r#"<svg viewBox="-100 -100 200 200"><path d="M-50 -50L50 -50L50 50" fill="none" stroke="red" stroke-width="20" stroke-linejoin="miter"/></svg>"#).unwrap();
        assert!(at(&svg.rasterize(px), px, corner.0, corner.1) > 200);
    }

    #[test]
    fn shade_runs_keep_the_paths_in_their_order() {
        let icon = Icon::from_webui("WEBUI-ICON-X\nM0 0L1 1\nbi|M0 0L2 2\nbi|M0 0L3 3\nM0 0L4 4\ntri|M0 0L5 5").unwrap();
        let runs: Vec<(Shade, usize)> = icon.shade_runs().iter().map(|(s, i)| (*s, i.path_count())).collect();
        assert_eq!(runs, [(Shade::Primary, 1), (Shade::Secondary, 2), (Shade::Primary, 1), (Shade::Tertiary, 1)]);
        assert!(Icon::from_webui("WEBUI-ICON-NONE").unwrap().shade_runs().is_empty());
    }

    #[test]
    fn icons_are_images_and_icon_buttons_are_buttons_named_for_screen_readers() {
        let icon = Icon::from_webui(PLUG).unwrap();
        let mut h = Harness::new_state(
            move |ui, clicks: &mut u32| {
                ui.icon(&icon, 24.0);
                ui.icon_labeled(&icon, 24.0, "Connected");
                if ui.icon_button(&icon, "Plugins").clicked() {
                    *clicks += 1;
                }
            },
            0,
        );
        assert_eq!(h.all(Role::Image).len(), 2);
        h.get(Role::Image, "Connected");
        h.click(Role::Button, "Plugins");
        assert_eq!(*h.state(), 1);
        // Rasterized once for each size it's drawn at
        let cached = h.ctx().state::<IconCache>(ICON_CACHE).placed.len();
        assert_eq!(cached, 2, "24 points, and the button's size");
    }

    /// What an SVG's open elements each keep is small and copied, never a copy of a value of the file's (a long
    /// `fill` in a deeply nested file was kept once for each element open); and paints are read as they were.
    #[test]
    fn an_svgs_open_elements_keep_no_copy_of_its_values() {
        fn copied<T: Copy>() {}
        copied::<SvgStyle>();
        assert_eq!(Paint::read(" none "), Paint::Nothing);
        assert_eq!(Paint::read("transparent"), Paint::Nothing);
        assert_eq!(Paint::read("#ff0000"), Paint::Color([255, 0, 0, 255]));
        assert_eq!(Paint::read("currentColor"), Paint::Unread);
        // A long fill round many nested groups: the shape inside is still painted by it
        let long = format!("url(#{})", "g".repeat(4096));
        let nested = format!(r#"<svg viewBox="0 0 10 10" fill="{long}">{}<rect width="10" height="10"/>{}</svg>"#, "<g>".repeat(500), "</g>".repeat(500));
        let icon = Icon::from_svg(&nested).unwrap();
        assert_eq!(icon.path_count(), 1);
        assert!(!icon.has_colors(), "a paint that isn't read is the colour it's drawn in");
        assert_eq!(icon.rasterize(10)[55], 255);
    }

    /// A Web UI icon of `n` curves whose handles reach far out of its box, stroked 1000 wide.
    fn hostile(n: usize) -> Icon {
        let mut d = String::from("WEBUI-ICON-X\n1000|M0 0Q");
        for i in 0..n {
            d.push_str(if i % 2 == 0 { "0 99999 0 0 " } else { "99999 0 0 0 " });
        }
        Icon::from_webui(&d).unwrap()
    }

    #[test]
    fn an_icon_too_complex_to_draw_is_drawn_as_nothing_after_little_work() {
        let (cov, work) = hostile(400).rasterize_counted(200);
        assert!(work.points <= MAX_POINTS, "{work:?}");
        assert!(work.stroke_points <= MAX_STROKE_POINTS, "{work:?}");
        assert!(work.raster_pixels <= MAX_RASTER_PIXELS, "{work:?}");
        assert!(cov.iter().all(|&v| v == 0), "refused");
        // A Web UI icon is far inside every budget, at the largest size it's drawn
        let (cov, work) = Icon::from_webui(PLUG).unwrap().rasterize_counted(512);
        assert!(cov.contains(&255));
        assert!(work.points * 4 < MAX_POINTS && work.stroke_points * 4 < MAX_STROKE_POINTS && work.raster_pixels * 4 < MAX_RASTER_PIXELS, "{work:?}");
    }

    #[test]
    fn a_stroke_width_from_the_file_is_no_wider_than_covers_the_box() {
        let icon = hostile(1);
        assert_eq!(icon.paths[0].stroke, Some(widest_stroke(WEBUI_VIEWBOX)));
        assert_eq!(Icon::from_webui("WEBUI-ICON-X\ninf|M0 0").unwrap().paths[0].stroke, Some(WEBUI_STROKE), "not a width");
        let stroked = Icon::from_path_data([0.0, 0.0, 10.0, 10.0], &["M0 0"]).unwrap().stroked(Some(1e30));
        assert_eq!(stroked.paths[0].stroke, Some(widest_stroke([0.0, 0.0, 10.0, 10.0])));
    }

    #[test]
    fn a_path_reaching_far_past_the_box_is_rasterized_only_where_the_icon_is() {
        // A square far larger than the box covers all of it, at the icon's size of pixels
        let icon = Icon::from_path_data([0.0, 0.0, 10.0, 10.0], &["M-1e7 -1e7H1e7V1e7H-1e7z"]).unwrap();
        let (cov, work) = icon.rasterize_counted(64);
        assert!(cov.iter().all(|&v| v == 255), "covered");
        assert!(work.raster_pixels <= 67 * 67, "{work:?}");
    }

    #[test]
    fn many_paths_rasterize_no_more_pixels_than_the_budget() {
        let paths: Vec<&str> = std::iter::repeat_n("M0 0H9V9H0z", 10_000).collect();
        let icon = Icon::from_path_data([0.0, 0.0, 9.0, 9.0], &paths).unwrap();
        let (_, work) = icon.rasterize_counted(256);
        assert!(work.raster_pixels <= MAX_RASTER_PIXELS, "{work:?}");
        // A few are drawn as SVG draws them
        let few = Icon::from_path_data([0.0, 0.0, 9.0, 9.0], &paths[..4]).unwrap().rasterize(256);
        assert!(few.iter().all(|&v| v == 255));
    }

    #[test]
    fn more_icons_than_the_cache_starts_with_are_each_rasterized_once() {
        let n = CACHE_MAX + 200;
        let icons: Vec<Icon> = (0..n).map(|i| Icon::from_path_data([0.0, 0.0, 10.0, 10.0], &[&format!("M0 0H9V{}z", 1.0 + i as f32 * 0.001)]).unwrap()).collect();
        // Each a size of its own on the frame after the atlas is filled
        let big = vec![255u8; 512 * 512 * 4];
        let mut h = Harness::new_state(
            move |ui, frame: &mut u32| {
                *frame += 1;
                if *frame == 4 {
                    while ui.ctx.fonts.add_image(512, 512, &big).is_some() {}
                }
                let size = if *frame < 4 { 4.0 } else { 5.0 };
                for icon in &icons {
                    ui.icon(icon, size);
                }
            },
            0,
        );
        let rasterized = |h: &mut Harness<u32>| h.ctx().state::<IconCache>(ICON_CACHE).rasterized;
        assert_eq!(rasterized(&mut h), n, "each once");
        h.step();
        h.step();
        assert_eq!(rasterized(&mut h), n, "none again");
        // The atlas fills, and starts again as the next frame begins: each is rasterized again,
        // at its new size, once
        h.step();
        h.step();
        assert_eq!(h.ctx().fonts.atlas().resets(), 1);
        h.step();
        h.step();
        assert_eq!(rasterized(&mut h), 2 * n);
        // Those placed before it started again were dropped to make room
        let cache = h.ctx().state::<IconCache>(ICON_CACHE);
        assert!(cache.placed.values().filter(|&&(_, r)| r == 0).count() < n, "{}", cache.placed.len());
        assert!(cache.placed.len() <= 2 * n, "{}", cache.placed.len());
    }

    #[test]
    fn an_icon_the_full_atlas_has_no_room_for_is_drawn_the_next_frame() {
        let icon = Icon::from_webui(PLUG).unwrap();
        let key = icon.key;
        let big = vec![255u8; 512 * 512 * 4];
        // On the second frame the atlas is filled, and the icon drawn at a new size
        let mut h = Harness::new_state(
            move |ui, frame: &mut u32| {
                *frame += 1;
                if *frame == 2 {
                    while ui.ctx.fonts.add_image(512, 512, &big).is_some() {}
                }
                ui.icon(&icon, if *frame == 1 { 24.0 } else { 30.0 });
            },
            0,
        );
        let placed = |h: &mut Harness<u32>, px: u32| h.ctx().state::<IconCache>(ICON_CACHE).placed.get(&(key, px)).copied();
        assert!(placed(&mut h, 24).is_some_and(|(at, r)| at.is_some() && r == 0), "placed on the first frame");
        let first = placed(&mut h, 24).unwrap().0.unwrap();
        let out = h.step();
        assert!(out.needs_repaint, "another frame draws it");
        assert_eq!(h.ctx().fonts.atlas().resets(), 0, "nothing placed this frame is drawn over");
        assert_eq!(placed(&mut h, 30), None, "not drawn, and not kept as having no room");
        let size = h.ctx().fonts.atlas().size();
        let texel = |h: &mut Harness<u32>, x: u32, y: u32| h.ctx().fonts.atlas().pixels()[((y * size + x) * 4 + 3) as usize];
        let shown: Vec<u8> = (first[0]..first[2]).map(|x| texel(&mut h, x, first[1] + 12)).collect();
        assert!(shown.iter().any(|&a| a > 0), "the first icon is still where it was");
        h.step();
        assert_eq!(h.ctx().fonts.atlas().resets(), 1, "started again as the frame began");
        assert!(placed(&mut h, 30).is_some_and(|(at, r)| at.is_some() && r == 1), "{:?}", placed(&mut h, 30));
    }

    /// The glyph quads `h` drew last frame, each with where it's drawn, its colour, and the
    /// atlas's alpha under its uv rect: what it shows, wherever in the atlas that is.
    fn glyphs_drawn<S>(h: &mut Harness<'_, S>) -> Vec<([f32; 4], [f32; 4], Vec<u8>)> {
        let quads: Vec<Quad> = h.output().quads.iter().filter(|q| q.kind == kind::GLYPH).copied().collect();
        let atlas = h.ctx().fonts.atlas();
        let size = atlas.size();
        quads
            .iter()
            .map(|q| {
                let [x0, y0, x1, y1] = q.uv.map(|v| v as u32);
                assert!(x1 <= size && y1 <= size, "{:?} inside the atlas, {size} square", q.uv);
                let alpha = (y0..y1).flat_map(|y| (x0..x1).map(move |x| (x, y))).map(|(x, y)| atlas.pixels()[((y * size + x) * 4 + 3) as usize]).collect();
                (q.rect, q.color, alpha)
            })
            .collect()
    }

    #[test]
    fn nothing_drawn_after_the_fonts_are_replaced_samples_the_old_atlas() {
        // Icons, a text field, rich text and a code editor, each keeping something of the fonts
        let app = || {
            let icon = Icon::from_webui(PLUG).unwrap();
            let mut text = String::from("Hello world");
            let mut editor = crate::widgets::CodeEditor::new("fn main() {\n    let x = 1;\n}\n");
            let rich = crate::widgets::RichText::new().text("Plain ").bold("bold ").code("code");
            move |ui: &mut Ui| {
                ui.icon(&icon, 24.0);
                ui.icon(&icon, 40.0);
                ui.text_edit(&mut text, "");
                ui.rich_label(&rich);
                ui.code_editor_at(Rect::from_min_size(vec2(0.0, 200.0), vec2(300.0, 100.0)), Id::new("code"), &mut editor);
            }
        };
        // What each frame shows with fonts it has had from the start
        let mut fresh = Harness::new(app());
        fresh.set_size(vec2(400.0, 400.0));
        fresh.steps(3);
        let want = glyphs_drawn(&mut fresh);
        assert!(want.len() > 20 && want.iter().all(|(_, _, a)| a.iter().any(|&v| v > 0)), "every glyph drawn has ink");
        let mut h = Harness::new(app());
        h.set_size(vec2(400.0, 400.0));
        h.steps(3);
        assert_eq!(glyphs_drawn(&mut h), want);
        // Replaced, then replaced again: each new Fonts counts its atlas and layouts from the
        // same start
        for round in 0..2 {
            // (Without the system's, as the harness's: the same fonts as the run compared with)
            let mut fonts = crate::text::test_fonts();
            fonts.set_system_fonts(false);
            h.ctx().fonts = fonts;
            h.steps(3);
            assert!(glyphs_drawn(&mut h) == want, "round {round}: drawn from the old atlas's places");
        }
    }

    /// A viewBox is four numbers: one with a field that isn't a number, or more or fewer, is
    /// refused (2026-12-03: `0 0 invalid 24 24` was read as `0 0 24 24`).
    #[test]
    fn a_view_box_of_anything_but_four_numbers_is_refused() {
        let svg = |vb: &str| Icon::from_svg(&format!(r#"<svg viewBox="{vb}"><path d="M0 0 L1 1"/></svg>"#));
        for bad in ["0 0 invalid 24 24", "0 0 24", "0 0 24 24 24", "0,0,24,x"] {
            assert_eq!(svg(bad), Err(IconError::BadViewBox), "{bad}");
        }
        assert!(svg("0 0 24 24").is_ok() && svg("0,0, 24,24").is_ok());
    }

    /// A self-closing `<svg/>` holds nothing: shapes after it aren't its (2026-12-03: they were
    /// drawn as if inside it).
    #[test]
    fn a_self_closing_svg_root_is_an_empty_icon() {
        let icon = Icon::from_svg(r#"<svg viewBox="0 0 24 24"/><path d="M0 0 L10 10 L0 10 Z"/>"#).unwrap();
        assert!(icon.paths.is_empty(), "{:?}", icon.paths);
        assert_eq!(icon.viewbox, [0.0, 0.0, 24.0, 24.0]);
        assert_eq!(Icon::from_svg(r#"<svg viewBox="0 0 0 24"/>"#), Err(IconError::BadViewBox), "its size is still checked");
    }

    /// An SVG `rect` with `rx` or `ry` has rounded corners: one radius given is both, each no
    /// more than half its side (2026-12-03: corners were square).
    #[test]
    fn a_rounded_svg_rect_has_rounded_corners() {
        let cov = |attrs: &str| Icon::from_svg(&format!(r#"<svg viewBox="0 0 20 20"><rect x="0" y="0" width="20" height="20" {attrs}/></svg>"#)).unwrap().rasterize(20);
        for attrs in [r#"rx="8""#, r#"ry="8""#, r#"rx="8" ry="8""#, r#"rx="50""#] {
            let c = cov(attrs);
            assert_eq!(at(&c, 20, 0, 0), 0, "{attrs}: the corner is cut");
            assert_eq!(at(&c, 20, 19, 19), 0, "{attrs}");
            assert_eq!(at(&c, 20, 10, 10), 255, "{attrs}: the middle is filled");
            // (Clamped to a circle, its top touches the side's middle: mostly covered)
            assert!(at(&c, 20, 10, 0) > 200, "{attrs}: the middle of a side is filled");
        }
        // No radius: square
        assert_eq!(at(&cov(""), 20, 0, 0), 255);
    }

    /// A rect, circle or ellipse of no size draws nothing, stroked or not, as SVG draws none
    /// (2026-12-03: a rect 0 wide was a stroked line).
    #[test]
    fn shapes_of_no_size_draw_nothing() {
        let paths = |shape: &str| Icon::from_svg(&format!(r#"<svg viewBox="0 0 20 20" stroke="black">{shape}</svg>"#)).unwrap().paths.len();
        for shape in [r#"<rect x="5" y="2" width="0" height="10"/>"#, r#"<rect width="-3" height="10"/>"#, r#"<rect width="10"/>"#, r#"<circle cx="5" cy="5" r="0"/>"#, r#"<ellipse cx="5" cy="5" rx="4" ry="0"/>"#, r#"<circle cx="5" cy="5"/>"#] {
            assert_eq!(paths(shape), 0, "{shape}");
        }
        assert_eq!(paths(r#"<rect width="3" height="3"/><circle r="2"/><ellipse rx="1" ry="2"/>"#), 3);
    }

    fn svg(body: &str) -> Icon {
        Icon::from_svg(&format!("<svg viewBox=\"0 0 24 24\">{body}</svg>")).unwrap()
    }

    /// A stroke width that isn't a number of at least 0 is passed over, for the one round it
    /// or 1 (2026-12-03: NaN drew nothing, infinite covered the box); and `ry="0"` (or `rx`)
    /// is given, making square corners (2026-12-03: it was none, rounding by the other).
    #[test]
    fn stroke_widths_that_arent_numbers_and_radii_of_0_are_read_as_svg_reads_them() {
        for w in ["NaN", "inf", "-2"] {
            let i = Icon::from_svg(&format!("<svg viewBox=\"0 0 24 24\" stroke-width=\"3\"><path d=\"M2 2H22\" stroke=\"#000\" fill=\"none\" stroke-width=\"{w}\"/></svg>")).unwrap();
            assert_eq!(i.paths[0].stroke, Some(3.0), "{w}");
        }
        let i = Icon::from_svg("<svg viewBox=\"0 0 24 24\" stroke-width=\"NaN\"><path d=\"M2 2H22\" stroke=\"#000\"/></svg>").unwrap();
        assert_eq!(i.paths[0].stroke, Some(1.0));
        let square = svg("<rect width=\"20\" height=\"20\" rx=\"8\" ry=\"0\"/>");
        assert!(!square.paths[0].d.contains('A'), "{}", square.paths[0].d);
    }

    /// Shapes hidden draw nothing: `transparent`, `opacity`, `fill-opacity` and
    /// `stroke-opacity` of 0, `display="none"` (on it or round it), and `visibility="hidden"`
    /// unless shown again (2026-12-03: each drew).
    #[test]
    fn hidden_shapes_draw_nothing() {
        let shown = |i: &Icon| i.paths.iter().filter(|p| p.fill || p.stroke.is_some()).count();
        let r = "<rect width=\"10\" height=\"10\"";
        for hidden in ["fill=\"transparent\"", "opacity=\"0\"", "fill-opacity=\"0\"", "display=\"none\"", "visibility=\"hidden\""] {
            assert_eq!(shown(&svg(&format!("{r} {hidden}/>"))), 0, "{hidden}");
        }
        assert_eq!(shown(&svg(&format!("<g display=\"none\">{r}/></g>{r}/>"))), 1);
        for root in ["display=\"none\"", "opacity=\"0\"", "visibility=\"hidden\""] {
            let i = Icon::from_svg(&format!("<svg viewBox=\"0 0 24 24\" {root}>{r}/></svg>")).unwrap();
            assert_eq!(shown(&i), 0, "the root's {root}");
        }
        assert_eq!(shown(&svg(&format!("<g opacity=\"0\">{r}/></g>"))), 0);
        assert_eq!(shown(&svg(&format!("<g visibility=\"hidden\">{r}/>{r} visibility=\"visible\"/></g>"))), 1);
        let i = svg(&format!("{r} fill=\"none\" stroke=\"#000\" stroke-opacity=\"0\"/>"));
        assert_eq!(shown(&i), 0);
        // A hidden shape's bad path draws nothing, and the shapes shown still load
        let i = svg(&format!("<g opacity=\"0\"><path d=\"M0 0 Q\"/></g><g visibility=\"hidden\"><path d=\"bad\"/>{r} visibility=\"visible\"/></g>"));
        assert_eq!(shown(&i), 1);
    }

    /// A `<g>`'s fill, stroke, stroke width and fill rule are its shapes' unless they say
    /// otherwise (2026-12-03: only the `<svg>`'s were); and `fill-rule="evenodd"` leaves a
    /// contour inside another empty (2026-12-03: filled, non-zero).
    #[test]
    fn a_groups_paint_is_its_shapes_and_even_odd_leaves_holes() {
        let i = svg("<g fill=\"none\" stroke=\"#000\" stroke-width=\"2\"><g><path d=\"M2 2H22\"/></g><path d=\"M2 4H22\" stroke-width=\"3\"/></g><path d=\"M0 0H4V4Z\"/>");
        let got: Vec<(bool, Option<f32>)> = i.paths.iter().map(|p| (p.fill, p.stroke)).collect();
        assert_eq!(got, vec![(false, Some(2.0)), (false, Some(3.0)), (true, None)]);
        let ring = "M2 2H22V22H2Z M8 8H16V16H8Z";
        let eo = svg(&format!("<g fill-rule=\"evenodd\"><path d=\"{ring}\"/></g>")).rasterize(24);
        let nz = svg(&format!("<path d=\"{ring}\"/>")).rasterize(24);
        assert_eq!((at(&eo, 24, 12, 12), at(&nz, 24, 12, 12)), (0, 255), "the middle");
        assert_eq!(at(&eo, 24, 4, 4), 255, "the ring");
    }

    /// An icon larger than the 512 pixels it's rasterized at is drawn at the size asked
    /// (2026-12-03: it was drawn 512 pixels, shrunk).
    #[test]
    fn an_icon_larger_than_its_raster_is_drawn_its_size() {
        let icon = Icon::from_path_data([0.0, 0.0, 10.0, 10.0], &["M0 0H10V10H0Z"]).unwrap();
        let mut h = Harness::new(move |ui| {
            ui.paint_icon(&icon, Rect::from_min_size(vec2(0.0, 0.0), vec2(800.0, 800.0)), Color::WHITE);
        });
        let widest = h.step().quads.iter().filter(|q| q.kind == kind::GLYPH).map(|q| q.rect[2] - q.rect[0]).fold(0.0f32, f32::max);
        assert_eq!(widest, 800.0);
    }
}
