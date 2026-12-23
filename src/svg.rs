//! SVG pictures drawn in their own colours, as a browser's `<img>` draws them: for a picture
//! such as a project's logo, where `widgets::Icon` draws an SVG's shapes in one colour.
//!
//! Read: shapes (`path`, `rect`, `circle`, `ellipse`, `line`, `polyline`, `polygon`), `g`, `a`,
//! `switch`, nested `svg`, `use` (of shapes, groups, `symbol`s), `transform`s, fills and strokes
//! in any CSS colour, `currentColor`, linear and radial gradients (both units,
//! `gradientTransform`, `href` to another gradient's stops and attributes, `spreadMethod`,
//! `stop-opacity`), `fill-opacity`, `stroke-opacity`, `opacity` (a group's as one layer),
//! `fill-rule`, stroke caps, joins and miter limits, `paint-order`, `visibility`, `display`,
//! `clip-path`, `mask`, and filters of `feGaussianBlur`, `feOffset`, `feFlood`, `feMerge`,
//! `feComposite`, `feBlend`, `feColorMatrix` and `feDropShadow`. Styles come from attributes,
//! `style` attributes, and `<style>` rules of single tags, classes and ids. Text is drawn in
//! Noto Sans (Fabric UI's own font) at its `font-size`, placed by `x`, `y`, `dx`, `dy` and
//! `text-anchor`, whatever font it names; bold (a `font-weight` of 600 or more) is that thickened
//! (unless it's stroked: its outline would show twice), and italic that slanted.
//!
//! Not read: dashes, markers, patterns (their fallback colour is used), `<image>`, text on a path,
//! and filters' work in linear RGB (they work in sRGB, as `color-interpolation-filters="sRGB"`).
//!
//! A file may come from anywhere, so what drawing one takes is bounded whatever it says: the
//! elements read and drawn, how deep they nest, the points its curves and strokes make, the
//! style rules matched, the pixels painted over each other, and the layers alive at once (the
//! constants below). Past a bound the rest isn't drawn, or is drawn without its group's effects.

use crate::geom::{Vec2, vec2};
use crate::images::DecodedImage;
use crate::path::{Polyline, Seg, ccw, clip_polygon, flatten, parse};
use crate::widgets::{svg_color, tag_end};
use fabric_font::{FillRule, Font, Outline, Segment, rasterize_filled};
use std::collections::HashMap;

/// The widest and tallest a picture is drawn.
pub const MAX_SIDE: u32 = 2048;
/// Elements read; more are passed over.
const MAX_NODES: usize = 100_000;
/// Points flattening the picture's lines and curves may make, and points its strokes' outlines may:
/// past them, what's left isn't drawn.
const MAX_POINTS: usize = 1 << 21;
/// How deep elements (and `use`s of them) are drawn.
const MAX_DEPTH: usize = 64;
/// Elements drawn (each `use` of one again), past which no more are: however its `use`s multiply.
const MAX_VISITS: usize = 200_000;
/// Layers (groups with opacity, filters, clips or masks) and filter steps drawn, each the
/// canvas's size: past them, groups are drawn without those.
const MAX_LAYERS: usize = 256;
/// How far a flattened curve strays from the curve, in pixels.
const TOLERANCE: f32 = 0.2;
/// What matching `<style>` rules to elements and giving them their declarations may cost (a rule
/// tried is 1, a declaration given its bytes): past it, elements keep the style they have.
const MAX_STYLE_WORK: usize = 1 << 24;
/// What reading the elements drawn may cost, each time one is drawn (its attributes' and text's
/// bytes, `Node::weight`): past it, nothing more is drawn.
const MAX_WORK: usize = 1 << 27;
/// Pixels painted, over all the shapes and layers, for each pixel of the picture, and in all:
/// past them, what's left isn't drawn.
const MAX_OVERDRAW: usize = 1024;
const MAX_PAINTED: usize = 1 << 30;
/// The most the layers and filter results alive at once may hold, in bytes: groups past it are
/// drawn without their opacity, filter, clip or mask.
const MAX_LAYER_BYTES: usize = 1 << 30;
/// Canvases a filter makes while it works, besides its named results.
const FILTER_SPARE: usize = 6;

type Matrix = [f32; 6];
const IDENTITY: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
/// Premultiplied RGBA, 0 to 1, a pixel at a time, row by row from the top.
type Canvas = Vec<[f32; 4]>;

/// Why an SVG couldn't be drawn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SvgError {
    /// There's no `<svg>` element.
    NotSvg,
    /// Its `viewBox` (or `width` and `height`) is missing, empty or not numbers, or the size
    /// asked is none or past `MAX_SIDE`.
    BadSize,
}

impl std::fmt::Display for SvgError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SvgError::NotSvg => write!(f, "not an SVG"),
            SvgError::BadSize => write!(f, "the SVG has no size"),
        }
    }
}

impl std::error::Error for SvgError {}

/// The picture's own size, in its units: its `viewBox`'s width and height, or its `width` and
/// `height`.
pub fn size(text: &str) -> Result<(f32, f32), SvgError> {
    let doc = Doc::parse(text).ok_or(SvgError::NotSvg)?;
    let vb = doc.viewbox().ok_or(SvgError::BadSize)?;
    Ok((vb[2], vb[3]))
}

/// The SVG `text` drawn `width` by `height` pixels in its own colours, its view box fitted in as
/// its `preserveAspectRatio` says (centered, whole, when it doesn't): RGBA, not premultiplied,
/// rows from the top, as `Context::load_image` takes them, anti-aliased, transparent where it
/// draws nothing.
pub fn rasterize(text: &str, width: u32, height: u32) -> Result<DecodedImage, SvgError> {
    if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
        return Err(SvgError::BadSize);
    }
    let doc = Doc::parse(text).ok_or(SvgError::NotSvg)?;
    let vb = doc.viewbox().ok_or(SvgError::BadSize)?;
    let (w, h) = (width as usize, height as usize);
    let root = &doc.nodes[doc.root];
    let view = view_transform(vb, [0.0, 0.0, width as f32, height as f32], root.attr("preserveAspectRatio").unwrap_or(""));
    let mut r = Renderer {
        doc: &doc,
        w,
        h,
        vp: (vb[2], vb[3]),
        points: MAX_POINTS,
        stroke_points: MAX_POINTS,
        font: None,
        using: Vec::new(),
        depth: 0,
        visits: MAX_VISITS,
        layers: MAX_LAYERS,
        work: MAX_WORK,
        area: (w * h).saturating_mul(MAX_OVERDRAW).min(MAX_PAINTED),
        alive: 0,
        most_alive: most_alive(w, h),
    };
    let mut out: Canvas = vec![[0.0; 4]; w * h];
    r.render(doc.root, view, &Style::default(), &mut out);
    let mut rgba = Vec::with_capacity(w * h * 4);
    for p in out {
        let a = p[3].clamp(0.0, 1.0);
        if a <= 0.0 {
            rgba.extend([0, 0, 0, 0]);
            continue;
        }
        let c = |v: f32| ((v / a).clamp(0.0, 1.0) * 255.0).round() as u8;
        rgba.extend([c(p[0]), c(p[1]), c(p[2]), (a * 255.0).round() as u8]);
    }
    Ok(DecodedImage { width, height, rgba })
}

// ---- Reading the file ----

enum Child {
    El(usize),
    Text(String),
}

struct Node {
    /// Its name without a namespace prefix (`svg:rect` is `rect`).
    name: String,
    attrs: Vec<(String, String)>,
    /// Its style properties: attributes, then `<style>` rules, then its `style` attribute.
    props: HashMap<String, String>,
    children: Vec<Child>,
    /// What reading it costs each time it's drawn: its attributes', style's and text's bytes, and
    /// its children's count.
    weight: usize,
    /// A `filter`'s steps: its primitives, and each one's own children (a merge's nodes).
    filter_steps: usize,
}

impl Node {
    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    /// A style property, None when not said or `inherit`.
    fn prop(&self, name: &str) -> Option<&str> {
        self.props.get(name).map(|v| v.trim()).filter(|v| *v != "inherit")
    }

    fn href(&self) -> Option<&str> {
        self.attr("href").or_else(|| self.attr("xlink:href")).and_then(|h| h.trim().strip_prefix('#'))
    }

    fn elements(&self) -> impl Iterator<Item = usize> + '_ {
        self.children.iter().filter_map(|c| match c {
            Child::El(i) => Some(*i),
            Child::Text(_) => None,
        })
    }
}

struct Doc {
    nodes: Vec<Node>,
    root: usize,
    ids: HashMap<String, usize>,
}

impl Doc {
    fn parse(text: &str) -> Option<Doc> {
        let mut nodes: Vec<Node> = Vec::new();
        let mut stack: Vec<usize> = Vec::new();
        // How many elements of each name are open: a closing tag of a name that isn't looks at none
        let mut open: HashMap<String, usize> = HashMap::new();
        let add_text = |nodes: &mut Vec<Node>, stack: &[usize], s: String| {
            if let Some(&p) = stack.last() {
                nodes[p].children.push(Child::Text(s));
            }
        };
        let mut i = 0;
        while i < text.len() {
            let rest = &text[i..];
            if let Some(r) = rest.strip_prefix("<!--") {
                i = r.find("-->").map_or(text.len(), |e| i + 4 + e + 3);
                continue;
            }
            if let Some(r) = rest.strip_prefix("<![CDATA[") {
                let e = r.find("]]>").unwrap_or(r.len());
                add_text(&mut nodes, &stack, r[..e].to_string());
                i = (i + 9 + e + 3).min(text.len());
                continue;
            }
            if rest.starts_with("<!") || rest.starts_with("<?") {
                i = tag_end(text, i).map_or(text.len(), |e| e + 1);
                continue;
            }
            if rest.starts_with('<') {
                let Some(end) = tag_end(text, i) else { break };
                let tag = &text[i + 1..end];
                i = end + 1;
                if let Some(close) = tag.strip_prefix('/') {
                    let name = local(close.trim());
                    // (To the element it closes, any left open inside it closed too)
                    if open.get(&name).is_some_and(|n| *n > 0)
                        && let Some(at) = stack.iter().rposition(|&n| nodes[n].name == name)
                    {
                        for n in stack.drain(at..) {
                            if let Some(count) = open.get_mut(&nodes[n].name) {
                                *count = count.saturating_sub(1);
                            }
                        }
                    }
                    continue;
                }
                if nodes.len() >= MAX_NODES {
                    break;
                }
                let closed = tag.trim_end().ends_with('/');
                let (name, attrs) = read_tag(tag.trim_end().trim_end_matches('/'));
                let id = nodes.len();
                if !closed {
                    *open.entry(name.clone()).or_default() += 1;
                }
                nodes.push(Node { name, attrs, props: HashMap::new(), children: Vec::new(), weight: 0, filter_steps: 0 });
                if let Some(&p) = stack.last() {
                    nodes[p].children.push(Child::El(id));
                }
                if !closed {
                    stack.push(id);
                }
                continue;
            }
            let e = rest.find('<').unwrap_or(rest.len());
            add_text(&mut nodes, &stack, decode_entities(&rest[..e]));
            i += e;
        }
        let root = nodes.iter().position(|n| n.name == "svg")?;
        let mut css = String::new();
        for n in nodes.iter().filter(|n| n.name == "style") {
            for c in &n.children {
                if let Child::Text(t) = c {
                    css.push_str(t);
                }
            }
        }
        let rules = parse_css(&css);
        let mut style_work = MAX_STYLE_WORK;
        let mut ids = HashMap::new();
        for (i, n) in nodes.iter_mut().enumerate() {
            let mut props: HashMap<String, String> = n.attrs.iter().cloned().collect();
            let classes: Vec<&str> = n.attr("class").map(|c| c.split_whitespace().collect()).unwrap_or_default();
            for r in &rules {
                // (Past what styling may cost, the rules left give nothing more, to this element or any after)
                let tried = 1 + r.classes.len() * classes.len();
                let cost = if r.matches(&n.name, n.attr("id"), &classes) { tried + r.weight } else { tried };
                let Some(left) = style_work.checked_sub(cost) else {
                    style_work = 0;
                    break;
                };
                style_work = left;
                if cost > tried {
                    props.extend(r.decls.iter().cloned());
                }
            }
            if let Some(s) = n.attr("style") {
                props.extend(parse_decls(s));
            }
            let text: usize = n.children.iter().map(|c| if let Child::Text(t) = c { t.len() } else { 0 }).sum();
            let said: usize = n.attrs.iter().map(|(k, v)| k.len() + v.len() + 8).sum::<usize>() + props.iter().map(|(k, v)| k.len() + v.len() + 8).sum::<usize>();
            n.weight = 16 + said + text + 4 * n.children.len();
            n.props = props;
            if let Some(id) = n.attr("id") {
                ids.entry(id.to_string()).or_insert(i);
            }
        }
        for i in 0..nodes.len() {
            if nodes[i].name == "filter" {
                let steps = nodes[i].elements().map(|p| 1 + nodes[p].elements().count()).sum();
                nodes[i].filter_steps = steps;
            }
        }
        Some(Doc { nodes, root, ids })
    }

    fn get(&self, id: &str) -> Option<usize> {
        self.ids.get(id).copied()
    }

    /// The root's view box: its `viewBox`, or `0 0 width height`.
    fn viewbox(&self) -> Option<[f32; 4]> {
        let root = &self.nodes[self.root];
        let vb = match root.attr("viewBox").map(numbers) {
            Some(n) if n.len() == 4 => [n[0], n[1], n[2], n[3]],
            _ => [0.0, 0.0, length(root.attr("width")?, 0.0, 16.0)?, length(root.attr("height")?, 0.0, 16.0)?],
        };
        (vb.iter().all(|v| v.is_finite()) && vb[2] > 0.0 && vb[3] > 0.0).then_some(vb)
    }
}

/// A name without its namespace prefix.
fn local(name: &str) -> String {
    name.rsplit(':').next().unwrap_or(name).to_string()
}

/// A tag's name and attributes (values with their entities read).
fn read_tag(tag: &str) -> (String, Vec<(String, String)>) {
    let name_end = tag.find(|c: char| c.is_whitespace()).unwrap_or(tag.len());
    let name = local(&tag[..name_end]);
    let mut attrs = Vec::new();
    let mut rest = &tag[name_end..];
    loop {
        rest = rest.trim_start();
        if rest.is_empty() {
            break;
        }
        let key_end = rest.find(|c: char| c == '=' || c.is_whitespace()).unwrap_or(rest.len());
        let key = rest[..key_end].to_string();
        rest = rest[key_end..].trim_start();
        let Some(after) = rest.strip_prefix('=') else {
            if key_end == 0 {
                rest = &rest[rest.chars().next().map_or(0, char::len_utf8)..];
            }
            continue;
        };
        let after = after.trim_start();
        let value = match after.chars().next() {
            Some(q @ ('"' | '\'')) => match after[1..].find(q) {
                Some(end) => {
                    rest = &after[end + 2..];
                    &after[1..1 + end]
                }
                None => {
                    rest = "";
                    &after[1..]
                }
            },
            _ => {
                let end = after.find(char::is_whitespace).unwrap_or(after.len());
                rest = &after[end..];
                &after[..end]
            }
        };
        attrs.push((key, decode_entities(value)));
    }
    (name, attrs)
}

/// XML's entities (`&amp;`, `&#65;`, `&#x41;`...) as the characters they stand for.
fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        // (An entity is short: its end is looked for only that far, not through all the text after each `&`)
        let Some(end) = tail.bytes().take(12).position(|b| b == b';') else {
            out.push('&');
            rest = &tail[1..];
            continue;
        };
        let ent = &tail[1..end];
        let c = match ent {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some('\u{a0}'),
            _ => ent
                .strip_prefix("#x")
                .or_else(|| ent.strip_prefix("#X"))
                .and_then(|h| u32::from_str_radix(h, 16).ok())
                .or_else(|| ent.strip_prefix('#').and_then(|d| d.parse().ok()))
                .and_then(char::from_u32),
        };
        match c {
            Some(c) => {
                out.push(c);
                rest = &tail[end + 1..];
            }
            None => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// A `<style>` rule of one simple selector (a tag, classes, an id, or `*`).
struct Rule {
    tag: Option<String>,
    id: Option<String>,
    classes: Vec<String>,
    /// Its declarations, shared with the other selectors of its block.
    decls: std::rc::Rc<[(String, String)]>,
    /// What giving an element its declarations costs (`MAX_STYLE_WORK`).
    weight: usize,
}

impl Rule {
    fn matches(&self, name: &str, id: Option<&str>, classes: &[&str]) -> bool {
        self.tag.as_deref().is_none_or(|t| t == name) && self.id.as_deref().is_none_or(|i| Some(i) == id) && self.classes.iter().all(|c| classes.contains(&c.as_str()))
    }

    fn specificity(&self) -> u32 {
        u32::from(self.tag.is_some()) + 10 * self.classes.len() as u32 + 100 * u32::from(self.id.is_some())
    }
}

/// CSS's rules of simple selectors, by specificity (then order), so later ones win. Rules with
/// other selectors (descendants, pseudo-classes) and at-rules are passed over.
fn parse_css(css: &str) -> Vec<Rule> {
    let mut text = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(at) = rest.find("/*") {
        text.push_str(&rest[..at]);
        rest = rest[at + 2..].find("*/").map_or("", |e| &rest[at + 2 + e + 2..]);
    }
    text.push_str(rest);
    let mut rules = Vec::new();
    for block in text.split('}') {
        let Some((sels, body)) = block.split_once('{') else { continue };
        if sels.contains('@') {
            continue;
        }
        let decls: std::rc::Rc<[(String, String)]> = parse_decls(body).into();
        let weight = decls.iter().map(|(k, v)| k.len() + v.len() + 32).sum();
        for sel in sels.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            if sel.contains(|c: char| c.is_whitespace() || ">+~:[".contains(c)) {
                continue;
            }
            let mut rule = Rule { tag: None, id: None, classes: Vec::new(), decls: decls.clone(), weight };
            let mut part = String::new();
            let mut kind = ' ';
            let push = |kind: char, part: &str, rule: &mut Rule| match kind {
                '.' => rule.classes.push(part.to_string()),
                '#' => rule.id = Some(part.to_string()),
                _ if !part.is_empty() && part != "*" => rule.tag = Some(part.to_string()),
                _ => {}
            };
            for c in sel.chars() {
                if c == '.' || c == '#' {
                    push(kind, &part, &mut rule);
                    part.clear();
                    kind = c;
                } else {
                    part.push(c);
                }
            }
            push(kind, &part, &mut rule);
            rules.push(rule);
        }
    }
    rules.sort_by_key(Rule::specificity);
    rules
}

/// `name: value;` declarations.
fn parse_decls(s: &str) -> Vec<(String, String)> {
    s.split(';')
        .filter_map(|d| d.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().trim_end_matches("!important").trim().to_string()))
        .filter(|(k, v)| !k.is_empty() && !v.is_empty())
        .collect()
}

/// The numbers in a list (`1,2 -3.5e2.5`), as SVG writes them.
fn numbers(s: &str) -> Vec<f32> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if !(c.is_ascii_digit() || c == b'-' || c == b'+' || c == b'.') {
            i += 1;
            continue;
        }
        let start = i;
        if c == b'-' || c == b'+' {
            i += 1;
        }
        let mut dot = false;
        while i < b.len() && (b[i].is_ascii_digit() || (b[i] == b'.' && !dot)) {
            dot |= b[i] == b'.';
            i += 1;
        }
        if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
            let mut j = i + 1;
            if j < b.len() && (b[j] == b'-' || b[j] == b'+') {
                j += 1;
            }
            if j < b.len() && b[j].is_ascii_digit() {
                i = j;
                while i < b.len() && b[i].is_ascii_digit() {
                    i += 1;
                }
            }
        }
        match s[start..i].parse::<f32>() {
            Ok(v) => out.push(v),
            Err(_) => i = start + 1,
        }
    }
    out
}

/// A length in user units: a number, with a unit, or a percentage of `reference`; `em` is
/// `font` big.
fn length(v: &str, reference: f32, font: f32) -> Option<f32> {
    let v = v.trim();
    let units = [("%", reference / 100.0), ("px", 1.0), ("pt", 4.0 / 3.0), ("pc", 16.0), ("mm", 96.0 / 25.4), ("cm", 96.0 / 2.54), ("in", 96.0), ("em", font), ("ex", font / 2.0)];
    let (num, k) = units.iter().find_map(|(u, k)| v.strip_suffix(u).map(|n| (n, *k))).unwrap_or((v, 1.0));
    num.trim().parse::<f32>().ok().map(|n| n * k).filter(|n| n.is_finite())
}

/// An opacity: a number or a percentage, 0 to 1.
fn opacity(v: &str) -> Option<f32> {
    let v = v.trim();
    let o = match v.strip_suffix('%') {
        Some(p) => p.trim().parse::<f32>().ok()? / 100.0,
        None => v.parse::<f32>().ok()?,
    };
    (!o.is_nan()).then(|| o.clamp(0.0, 1.0))
}

/// A CSS colour, RGBA, 0 to 1, not premultiplied.
fn color(v: &str) -> Option<[f32; 4]> {
    let v = v.trim().to_ascii_lowercase();
    if v == "transparent" {
        return Some([0.0; 4]);
    }
    if let Some(inner) = v.strip_prefix("hsla(").or_else(|| v.strip_prefix("hsl(")).and_then(|r| r.strip_suffix(')')) {
        let parts: Vec<&str> = inner.split(|c: char| c == ',' || c == '/' || c.is_whitespace()).filter(|p| !p.is_empty()).collect();
        if parts.len() < 3 {
            return None;
        }
        let h = parts[0].trim_end_matches("deg").parse::<f32>().ok()?.rem_euclid(360.0) / 60.0;
        let pc = |p: &str| p.trim_end_matches('%').parse::<f32>().ok().map(|x| (x / 100.0).clamp(0.0, 1.0));
        let (s, l) = (pc(parts[1])?, pc(parts[2])?);
        let a = parts.get(3).map_or(Some(1.0), |a| opacity(a))?;
        let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
        let x = c * (1.0 - (h % 2.0 - 1.0).abs());
        let (r, g, b) = match h as u32 {
            0 => (c, x, 0.0),
            1 => (x, c, 0.0),
            2 => (0.0, c, x),
            3 => (0.0, x, c),
            4 => (x, 0.0, c),
            _ => (c, 0.0, x),
        };
        let m = l - c / 2.0;
        return Some([r + m, g + m, b + m, a]);
    }
    let rgba = svg_color(&v).or_else(|| {
        let i = NAMED.binary_search_by(|(n, _)| n.cmp(&v.as_str())).ok()?;
        let c = NAMED[i].1;
        Some([(c >> 16) as u8, (c >> 8) as u8, c as u8, 255])
    })?;
    Some(rgba.map(|c| f32::from(c) / 255.0))
}

// ---- Transforms ----

/// `a` after `b`.
fn mul(a: Matrix, b: Matrix) -> Matrix {
    let [a0, a1, a2, a3, a4, a5] = a;
    let [b0, b1, b2, b3, b4, b5] = b;
    [a0 * b0 + a2 * b1, a1 * b0 + a3 * b1, a0 * b2 + a2 * b3, a1 * b2 + a3 * b3, a0 * b4 + a2 * b5 + a4, a1 * b4 + a3 * b5 + a5]
}

fn apply(m: Matrix, p: Vec2) -> Vec2 {
    vec2(m[0] * p.x + m[2] * p.y + m[4], m[1] * p.x + m[3] * p.y + m[5])
}

fn invert(m: Matrix) -> Option<Matrix> {
    let det = m[0] * m[3] - m[1] * m[2];
    if det.abs() < 1e-12 || !det.is_finite() {
        return None;
    }
    let (a, b, c, d) = (m[3] / det, -m[1] / det, -m[2] / det, m[0] / det);
    Some([a, b, c, d, -(a * m[4] + c * m[5]), -(b * m[4] + d * m[5])])
}

fn translate(x: f32, y: f32) -> Matrix {
    [1.0, 0.0, 0.0, 1.0, x, y]
}

/// How much `m` scales lengths, on average.
fn scale_of(m: Matrix) -> f32 {
    (m[0] * m[3] - m[1] * m[2]).abs().sqrt()
}

/// A `transform` attribute; nothing for one that can't be read, as SVG does.
fn parse_transform(v: &str) -> Matrix {
    let mut m = IDENTITY;
    let mut rest = v;
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == ',');
        if rest.is_empty() {
            return m;
        }
        let (Some(open), Some(close)) = (rest.find('('), rest.find(')')) else { return IDENTITY };
        if close < open {
            return IDENTITY;
        }
        let name = rest[..open].trim();
        let a = numbers(&rest[open + 1..close]);
        let t = match (name, a.len()) {
            ("matrix", 6) => [a[0], a[1], a[2], a[3], a[4], a[5]],
            ("translate", 1) => translate(a[0], 0.0),
            ("translate", 2) => translate(a[0], a[1]),
            ("scale", 1) => [a[0], 0.0, 0.0, a[0], 0.0, 0.0],
            ("scale", 2) => [a[0], 0.0, 0.0, a[1], 0.0, 0.0],
            ("rotate", 1 | 3) => {
                let (s, c) = a[0].to_radians().sin_cos();
                let r = [c, s, -s, c, 0.0, 0.0];
                if a.len() == 3 { mul(translate(a[1], a[2]), mul(r, translate(-a[1], -a[2]))) } else { r }
            }
            ("skewX", 1) => [1.0, 0.0, a[0].to_radians().tan(), 1.0, 0.0, 0.0],
            ("skewY", 1) => [1.0, a[0].to_radians().tan(), 0.0, 1.0, 0.0, 0.0],
            _ => return IDENTITY,
        };
        m = mul(m, t);
        rest = &rest[close + 1..];
    }
}

/// Where a view box `vb` goes in a viewport `vp` (x, y, width, height), as
/// `preserveAspectRatio` `par` says.
fn view_transform(vb: [f32; 4], vp: [f32; 4], par: &str) -> Matrix {
    let mut words = par.split_whitespace();
    let align = words.next().unwrap_or("xMidYMid");
    let slice = words.next() == Some("slice");
    let (sx, sy) = (vp[2] / vb[2], vp[3] / vb[3]);
    if align == "none" {
        return [sx, 0.0, 0.0, sy, vp[0] - vb[0] * sx, vp[1] - vb[1] * sy];
    }
    let s = if slice { sx.max(sy) } else { sx.min(sy) };
    let at = |key: &str| if align.contains(&format!("{key}Min")) { 0.0 } else if align.contains(&format!("{key}Max")) { 1.0 } else { 0.5 };
    [s, 0.0, 0.0, s, vp[0] - vb[0] * s + (vp[2] - vb[2] * s) * at("x"), vp[1] - vb[1] * s + (vp[3] - vb[3] * s) * at("Y")]
}

// ---- Styles ----

#[derive(Clone, Debug, PartialEq)]
enum Paint {
    None,
    Color([f32; 4]),
    Current,
    /// A gradient's id, and what's painted when there's no such gradient.
    Url(String, Box<Paint>),
}

fn parse_paint(v: &str) -> Option<Paint> {
    let v = v.trim();
    match v {
        "none" => return Some(Paint::None),
        "currentColor" | "currentcolor" => return Some(Paint::Current),
        _ => {}
    }
    if let Some(r) = v.strip_prefix("url(") {
        let close = r.find(')')?;
        let id = r[..close].trim().trim_matches(|c| c == '"' || c == '\'').trim_start_matches('#').to_string();
        // (What's painted when there's no such gradient is a colour, never another gradient)
        let fallback = match r[close + 1..].trim() {
            "currentColor" | "currentcolor" => Paint::Current,
            c => color(c).map_or(Paint::None, Paint::Color),
        };
        return Some(Paint::Url(id, Box::new(fallback)));
    }
    color(v).map(Paint::Color)
}

#[derive(Copy, Clone, Debug, PartialEq)]
enum Cap {
    Butt,
    Round,
    Square,
}

#[derive(Copy, Clone, Debug, PartialEq)]
enum Join {
    Miter,
    Round,
    Bevel,
}

/// What an element takes from those round it, as it is there.
#[derive(Clone, Debug)]
struct Style {
    fill: Paint,
    stroke: Paint,
    fill_opacity: f32,
    stroke_opacity: f32,
    stroke_width: f32,
    even_odd: bool,
    clip_even_odd: bool,
    cap: Cap,
    join: Join,
    miter: f32,
    visible: bool,
    color: [f32; 4],
    font_size: f32,
    /// `font-weight`, 1 to 1000, and whether `font-style` is italic or oblique.
    weight: f32,
    italic: bool,
    /// `text-anchor`: how much of a line of text is left of where it's placed.
    anchor: f32,
    /// `paint-order` puts the stroke under the fill.
    stroke_first: bool,
}

impl Default for Style {
    fn default() -> Style {
        Style {
            fill: Paint::Color([0.0, 0.0, 0.0, 1.0]),
            stroke: Paint::None,
            fill_opacity: 1.0,
            stroke_opacity: 1.0,
            stroke_width: 1.0,
            even_odd: false,
            clip_even_odd: false,
            cap: Cap::Butt,
            join: Join::Miter,
            miter: 4.0,
            visible: true,
            color: [0.0, 0.0, 0.0, 1.0],
            font_size: 16.0,
            weight: 400.0,
            italic: false,
            anchor: 0.0,
            stroke_first: false,
        }
    }
}

impl Style {
    /// The style of `n`, inside this one: `diag` is the viewport's size for a percentage.
    fn inside(&self, n: &Node, diag: f32) -> Style {
        let mut s = self.clone();
        let p = |k: &str| n.prop(k);
        if let Some(c) = p("color").and_then(color) {
            s.color = c;
        }
        if let Some(v) = p("fill").and_then(parse_paint) {
            s.fill = v;
        }
        if let Some(v) = p("stroke").and_then(parse_paint) {
            s.stroke = v;
        }
        if let Some(o) = p("fill-opacity").and_then(opacity) {
            s.fill_opacity = o;
        }
        if let Some(o) = p("stroke-opacity").and_then(opacity) {
            s.stroke_opacity = o;
        }
        if let Some(f) = p("font-size").and_then(|v| length(v, self.font_size, self.font_size)).filter(|f| *f >= 0.0) {
            s.font_size = f;
        }
        match p("font-weight").map(str::trim) {
            Some("normal") => s.weight = 400.0,
            Some("bold") => s.weight = 700.0,
            // (As CSS steps them)
            Some("bolder") => s.weight = if self.weight < 350.0 { 400.0 } else { self.weight.max(if self.weight < 550.0 { 700.0 } else { 900.0 }) },
            Some("lighter") => s.weight = if self.weight < 550.0 { self.weight.min(100.0) } else if self.weight < 750.0 { 400.0 } else { 700.0 },
            Some(v) => s.weight = v.parse().ok().filter(|w| (1.0..=1000.0).contains(w)).unwrap_or(s.weight),
            None => {}
        }
        match p("font-style").map(str::trim) {
            Some("normal") => s.italic = false,
            Some(v) if v == "italic" || v.starts_with("oblique") => s.italic = true,
            _ => {}
        }
        if let Some(w) = p("stroke-width").and_then(|v| length(v, diag, s.font_size)).filter(|w| *w >= 0.0) {
            s.stroke_width = w;
        }
        match p("fill-rule") {
            Some("evenodd") => s.even_odd = true,
            Some("nonzero") => s.even_odd = false,
            _ => {}
        }
        match p("clip-rule") {
            Some("evenodd") => s.clip_even_odd = true,
            Some("nonzero") => s.clip_even_odd = false,
            _ => {}
        }
        match p("stroke-linecap") {
            Some("butt") => s.cap = Cap::Butt,
            Some("round") => s.cap = Cap::Round,
            Some("square") => s.cap = Cap::Square,
            _ => {}
        }
        match p("stroke-linejoin") {
            Some("miter" | "miter-clip" | "arcs") => s.join = Join::Miter,
            Some("round") => s.join = Join::Round,
            Some("bevel") => s.join = Join::Bevel,
            _ => {}
        }
        if let Some(m) = p("stroke-miterlimit").and_then(|v| v.parse::<f32>().ok()).filter(|m| *m >= 1.0) {
            s.miter = m;
        }
        match p("visibility") {
            Some("hidden" | "collapse") => s.visible = false,
            Some("visible") => s.visible = true,
            _ => {}
        }
        match p("text-anchor") {
            Some("start") => s.anchor = 0.0,
            Some("middle") => s.anchor = 0.5,
            Some("end") => s.anchor = 1.0,
            _ => {}
        }
        if let Some(order) = p("paint-order") {
            let (f, st) = (order.find("fill"), order.find("stroke"));
            s.stroke_first = match (f, st) {
                (Some(f), Some(st)) => st < f,
                (None, Some(_)) => true,
                _ => false,
            };
        }
        s
    }
}

// ---- Paints ----

struct Gradient {
    radial: bool,
    /// Pixels to the gradient's own space.
    inv: Matrix,
    /// x1 y1 x2 y2, or cx cy r fx fy.
    p: [f32; 5],
    stops: Vec<(f32, [f32; 4])>,
    /// 0 pad, 1 reflect, 2 repeat.
    spread: u8,
}

impl Gradient {
    /// The colour at a pixel, not premultiplied.
    fn at(&self, x: f32, y: f32) -> [f32; 4] {
        let q = apply(self.inv, vec2(x, y));
        let t = if self.radial {
            let [cx, cy, r, fx, fy] = self.p;
            let pd = vec2(q.x - fx, q.y - fy);
            let cd = vec2(cx - fx, cy - fy);
            let a = cd.x * cd.x + cd.y * cd.y - r * r;
            let b = pd.x * cd.x + pd.y * cd.y;
            let c = pd.x * pd.x + pd.y * pd.y;
            if a.abs() < 1e-9 {
                if b.abs() < 1e-9 { 0.0 } else { c / (2.0 * b) }
            } else {
                (b - (b * b - a * c).max(0.0).sqrt()) / a
            }
        } else {
            let [x1, y1, x2, y2, _] = self.p;
            let d = vec2(x2 - x1, y2 - y1);
            let dd = d.x * d.x + d.y * d.y;
            if dd <= 0.0 { 1.0 } else { ((q.x - x1) * d.x + (q.y - y1) * d.y) / dd }
        };
        let t = match self.spread {
            1 => {
                let m = t.rem_euclid(2.0);
                if m > 1.0 { 2.0 - m } else { m }
            }
            2 => t.rem_euclid(1.0),
            _ => t.clamp(0.0, 1.0),
        };
        let s = &self.stops;
        if t <= s[0].0 {
            return s[0].1;
        }
        for w in s.windows(2) {
            let ((o0, c0), (o1, c1)) = (w[0], w[1]);
            if t <= o1 {
                let k = if o1 > o0 { (t - o0) / (o1 - o0) } else { 1.0 };
                return [0, 1, 2, 3].map(|i| c0[i] + (c1[i] - c0[i]) * k);
            }
        }
        s[s.len() - 1].1
    }
}

enum Source {
    Solid([f32; 4]),
    Gradient(Gradient),
}

impl Source {
    fn at(&self, x: f32, y: f32) -> [f32; 4] {
        match self {
            Source::Solid(c) => *c,
            Source::Gradient(g) => g.at(x, y),
        }
    }
}

/// A coverage mask the canvas's size, and the part of it that covers anything.
struct Cov {
    /// The part of the canvas it covers: left, top, width, height.
    x0: usize,
    y0: usize,
    w: usize,
    h: usize,
    /// Its coverage there, 0 to 1, row by row.
    data: Vec<f32>,
}

impl Cov {
    const NONE: Cov = Cov { x0: 0, y0: 0, w: 0, h: 0, data: Vec::new() };

    fn at(&self, x: usize, y: usize) -> f32 {
        if x >= self.x0 && x < self.x0 + self.w && y >= self.y0 && y < self.y0 + self.h { self.data[(y - self.y0) * self.w + x - self.x0] } else { 0.0 }
    }

    /// Covering where either does.
    fn union(self, o: Cov) -> Cov {
        if o.w == 0 || o.h == 0 {
            return self;
        }
        if self.w == 0 || self.h == 0 {
            return o;
        }
        let (x0, y0) = (self.x0.min(o.x0), self.y0.min(o.y0));
        let (x1, y1) = ((self.x0 + self.w).max(o.x0 + o.w), (self.y0 + self.h).max(o.y0 + o.h));
        let (w, h) = (x1 - x0, y1 - y0);
        let mut data = vec![0.0; w * h];
        for y in y0..y1 {
            for x in x0..x1 {
                data[(y - y0) * w + x - x0] = self.at(x, y).max(o.at(x, y));
            }
        }
        Cov { x0, y0, w, h, data }
    }
}

// ---- Drawing ----

struct Renderer<'a> {
    doc: &'a Doc,
    w: usize,
    h: usize,
    /// The viewport's size in user units, for percentages.
    vp: (f32, f32),
    points: usize,
    stroke_points: usize,
    font: Option<Option<Font>>,
    /// `use`d elements being drawn, so one that uses itself stops.
    using: Vec<usize>,
    depth: usize,
    /// Elements still to be drawn, and layers (`MAX_VISITS`, `MAX_LAYERS`).
    visits: usize,
    layers: usize,
    /// What reading the elements drawn may still cost (`MAX_WORK`), and the pixels that may still
    /// be painted (`MAX_OVERDRAW`).
    work: usize,
    area: usize,
    /// Layers and filter results alive now, and the most that may be (`MAX_LAYER_BYTES`).
    alive: usize,
    most_alive: usize,
}

/// How many canvases of a picture `w` by `h` may be alive at once (`MAX_LAYER_BYTES`).
fn most_alive(w: usize, h: usize) -> usize {
    MAX_LAYER_BYTES / (w.max(1) * h.max(1) * std::mem::size_of::<[f32; 4]>())
}

/// Elements that draw nothing where they are.
const NOT_DRAWN: [&str; 17] = ["defs", "clipPath", "mask", "symbol", "pattern", "marker", "linearGradient", "radialGradient", "filter", "title", "desc", "metadata", "style", "script", "foreignObject", "image", "font"];
const SHAPES: [&str; 7] = ["path", "rect", "circle", "ellipse", "line", "polyline", "polygon"];

impl Renderer<'_> {
    fn diag(&self) -> f32 {
        ((self.vp.0 * self.vp.0 + self.vp.1 * self.vp.1) / 2.0).sqrt()
    }

    fn blank(&self) -> Canvas {
        vec![[0.0; 4]; self.w * self.h]
    }

    /// Takes `cost` from the work left: false, and nothing more is drawn, when there isn't that much.
    fn spend(&mut self, cost: usize) -> bool {
        match self.work.checked_sub(cost) {
            Some(left) => {
                self.work = left;
                true
            }
            None => {
                self.work = 0;
                self.visits = 0;
                false
            }
        }
    }

    /// Takes what reading `node` costs (`Node::weight`) from the work left.
    fn charge(&mut self, node: usize) -> bool {
        self.spend(self.doc.nodes[node].weight)
    }

    fn render(&mut self, node: usize, ctm: Matrix, parent: &Style, out: &mut Canvas) {
        let doc = self.doc;
        let n = &doc.nodes[node];
        if self.depth >= MAX_DEPTH || self.visits == 0 || NOT_DRAWN.contains(&n.name.as_str()) || n.prop("display") == Some("none") || !self.charge(node) {
            return;
        }
        self.visits -= 1;
        let style = parent.inside(n, self.diag());
        let m = mul(ctm, n.attr("transform").map_or(IDENTITY, parse_transform));
        let alpha = n.prop("opacity").and_then(opacity).unwrap_or(1.0);
        if alpha <= 0.0 {
            return;
        }
        let url = |k: &str| n.prop(k).and_then(|v| v.strip_prefix("url(")).and_then(|v| v.split(')').next()).map(|v| v.trim().trim_matches(|c| c == '"' || c == '\'').trim_start_matches('#'));
        let (filter, clip, mask) = (url("filter"), url("clip-path"), url("mask"));
        // (A filter or mask that isn't there draws nothing, as SVG says; a clip that isn't, clips nothing)
        let filter = match filter {
            Some(f) => match doc.get(f).filter(|&f| doc.nodes[f].name == "filter") {
                Some(f) => Some(f),
                None => return,
            },
            None => None,
        };
        let mask = match mask {
            Some(id) => match doc.get(id).filter(|&k| doc.nodes[k].name == "mask") {
                Some(k) => Some(k),
                None => return,
            },
            None => None,
        };
        let clip = clip.and_then(|c| doc.get(c)).filter(|&c| doc.nodes[c].name == "clipPath");
        self.depth += 1;
        let steps = 1 + filter.map_or(0, |f| doc.nodes[f].filter_steps) + usize::from(mask.is_some());
        // (Each step works over the whole canvas, and the canvases it keeps meanwhile must fit memory)
        let painted = steps.saturating_mul(self.w * self.h);
        let canvases = 1 + if filter.is_some() { FILTER_SPARE } else { 0 } + usize::from(mask.is_some());
        let plain = alpha >= 1.0 && filter.is_none() && clip.is_none() && mask.is_none();
        if plain || self.layers < steps || self.area < painted || self.alive + canvases > self.most_alive {
            self.contents(node, m, &style, out);
        } else {
            self.layers -= steps;
            self.area -= painted;
            self.alive += 1;
            let mut layer = self.blank();
            self.contents(node, m, &style, &mut layer);
            let bbox = if filter.is_some() || clip.is_some() || mask.is_some() { self.bbox(node, IDENTITY) } else { None };
            if let Some(f) = filter {
                layer = self.filter(layer, f, bbox, m);
            }
            if let Some(c) = clip {
                self.clip(&mut layer, c, bbox, m);
            }
            if let Some(k) = mask {
                self.mask(&mut layer, k, bbox, m);
            }
            for (d, s) in out.iter_mut().zip(&layer) {
                let a = s[3] * alpha;
                if a > 0.0 {
                    for i in 0..4 {
                        d[i] = s[i] * alpha + d[i] * (1.0 - a);
                    }
                }
            }
            self.alive -= 1;
        }
        self.depth -= 1;
    }

    /// What `node` draws, in its user space `m` (its own transform applied).
    fn contents(&mut self, node: usize, m: Matrix, style: &Style, out: &mut Canvas) {
        let doc = self.doc;
        let n = &doc.nodes[node];
        match n.name.as_str() {
            "svg" if node != doc.root => {
                let inner = self.viewport(n, m);
                for c in n.elements() {
                    self.render(c, inner, style, out);
                }
            }
            "svg" | "g" | "a" => {
                for c in n.elements() {
                    self.render(c, m, style, out);
                }
            }
            "switch" => {
                if let Some(c) = n.elements().find(|&c| !NOT_DRAWN.contains(&doc.nodes[c].name.as_str())) {
                    self.render(c, m, style, out);
                }
            }
            "use" => {
                let Some(target) = n.href().and_then(|id| doc.get(id)) else { return };
                if self.using.contains(&target) || target == node {
                    return;
                }
                self.using.push(target);
                let t = &doc.nodes[target];
                let at = mul(m, translate(self.len_x(n.attr("x")), self.len_y(n.attr("y"))));
                if t.name == "symbol" || t.name == "svg" {
                    if t.prop("display") != Some("none") && self.charge(target) {
                        let s = style.inside(t, self.diag());
                        let inner = self.symbol_view(t, n, at);
                        let inner = mul(inner, t.attr("transform").map_or(IDENTITY, parse_transform));
                        for c in t.elements() {
                            self.render(c, inner, &s, out);
                        }
                    }
                } else {
                    self.render(target, at, style, out);
                }
                self.using.pop();
            }
            "text" => {
                let runs = self.text_runs(node, style);
                let bbox = runs_bbox(&runs);
                for (segs, s) in runs {
                    if let Some(lines) = flatten(&segs, |p| apply(m, p), TOLERANCE, &mut self.points) {
                        self.paint_lines(&lines, bbox, m, &s, true, out);
                    }
                }
            }
            name if SHAPES.contains(&name) => {
                if !style.visible {
                    return;
                }
                let Some(segs) = self.shape_segs(n) else { return };
                let bbox = self.segs_bbox(&segs, IDENTITY, m);
                let Some(lines) = flatten(&segs, |p| apply(m, p), TOLERANCE, &mut self.points) else { return };
                self.paint_lines(&lines, bbox, m, style, name != "line", out);
            }
            _ => {}
        }
    }

    fn len_x(&self, v: Option<&str>) -> f32 {
        v.and_then(|v| length(v, self.vp.0, 16.0)).unwrap_or(0.0)
    }

    fn len_y(&self, v: Option<&str>) -> f32 {
        v.and_then(|v| length(v, self.vp.1, 16.0)).unwrap_or(0.0)
    }

    /// A nested `<svg>`'s user space: placed at its `x`, `y`, its view box fitted in its size.
    fn viewport(&self, n: &Node, m: Matrix) -> Matrix {
        let (x, y) = (self.len_x(n.attr("x")), self.len_y(n.attr("y")));
        let w = n.attr("width").and_then(|v| length(v, self.vp.0, 16.0)).unwrap_or(self.vp.0);
        let h = n.attr("height").and_then(|v| length(v, self.vp.1, 16.0)).unwrap_or(self.vp.1);
        match n.attr("viewBox").map(numbers) {
            Some(vb) if vb.len() == 4 && vb[2] > 0.0 && vb[3] > 0.0 => mul(m, view_transform([vb[0], vb[1], vb[2], vb[3]], [x, y, w, h], n.attr("preserveAspectRatio").unwrap_or(""))),
            _ => mul(m, translate(x, y)),
        }
    }

    /// A `symbol` (or `svg`) `t` as `use` `u` places it, in `at` (the use's place).
    fn symbol_view(&self, t: &Node, u: &Node, at: Matrix) -> Matrix {
        let w = u.attr("width").or(t.attr("width")).and_then(|v| length(v, self.vp.0, 16.0)).unwrap_or(self.vp.0);
        let h = u.attr("height").or(t.attr("height")).and_then(|v| length(v, self.vp.1, 16.0)).unwrap_or(self.vp.1);
        match t.attr("viewBox").map(numbers) {
            Some(vb) if vb.len() == 4 && vb[2] > 0.0 && vb[3] > 0.0 => mul(at, view_transform([vb[0], vb[1], vb[2], vb[3]], [0.0, 0.0, w, h], t.attr("preserveAspectRatio").unwrap_or(""))),
            _ => at,
        }
    }

    /// A shape's outline, in its user units.
    fn shape_segs(&self, n: &Node) -> Option<Vec<Seg>> {
        let diag = self.diag();
        let num = |k: &str, r: f32| n.attr(k).and_then(|v| length(v, r, 16.0));
        let (vw, vh) = self.vp;
        let d = match n.name.as_str() {
            "path" => {
                let d = n.attr("d")?;
                // (A path is drawn up to where its data goes wrong, as SVG draws it)
                return match parse(d) {
                    Ok(s) => Some(s),
                    Err(e) => {
                        let good = d.get(..e.at)?;
                        parse(good).ok().or_else(|| parse(&good[..good.rfind(|c: char| c.is_ascii_alphabetic())?]).ok())
                    }
                };
            }
            "rect" => {
                let (x, y) = (num("x", vw).unwrap_or(0.0), num("y", vh).unwrap_or(0.0));
                let (w, h) = (num("width", vw)?, num("height", vh)?);
                if !(w > 0.0 && h > 0.0) {
                    return None;
                }
                let (rx, ry) = (num("rx", vw).filter(|r| *r >= 0.0), num("ry", vh).filter(|r| *r >= 0.0));
                let (rx, ry) = match (rx, ry) {
                    (Some(a), Some(b)) => (a, b),
                    (Some(a), None) | (None, Some(a)) => (a, a),
                    (None, None) => (0.0, 0.0),
                };
                let (rx, ry) = (rx.min(w / 2.0), ry.min(h / 2.0));
                if rx > 0.0 && ry > 0.0 {
                    let arc = |tx: f32, ty: f32| format!("A{rx} {ry} 0 0 1 {tx} {ty}");
                    format!("M{} {y}H{}{}V{}{}H{}{}V{}{}Z", x + rx, x + w - rx, arc(x + w, y + ry), y + h - ry, arc(x + w - rx, y + h), x + rx, arc(x, y + h - ry), y + ry, arc(x + rx, y))
                } else {
                    format!("M{x} {y}h{w}v{h}h{}z", -w)
                }
            }
            "circle" | "ellipse" => {
                let (cx, cy) = (num("cx", vw).unwrap_or(0.0), num("cy", vh).unwrap_or(0.0));
                let (rx, ry) = if n.name == "circle" {
                    let r = num("r", diag)?;
                    (r, r)
                } else {
                    let (rx, ry) = (num("rx", vw), num("ry", vh));
                    (rx.or(ry)?, ry.or(rx)?)
                };
                if !(rx > 0.0 && ry > 0.0) {
                    return None;
                }
                format!("M{} {cy}A{rx} {ry} 0 1 0 {} {cy}A{rx} {ry} 0 1 0 {} {cy}z", cx - rx, cx + rx, cx - rx)
            }
            "line" => format!("M{} {}L{} {}", num("x1", vw).unwrap_or(0.0), num("y1", vh).unwrap_or(0.0), num("x2", vw).unwrap_or(0.0), num("y2", vh).unwrap_or(0.0)),
            "polyline" | "polygon" => {
                let pts = numbers(n.attr("points")?);
                let mut d = String::new();
                for (k, xy) in pts.as_chunks::<2>().0.iter().enumerate() {
                    d.push_str(&format!("{}{} {}", if k == 0 { 'M' } else { 'L' }, xy[0], xy[1]));
                }
                if n.name == "polygon" && !d.is_empty() {
                    d.push('z');
                }
                d
            }
            _ => return None,
        };
        parse(&d).ok()
    }

    /// The bounds of `segs` through `m`, flattened finely enough for pixels drawn through `px`.
    fn segs_bbox(&mut self, segs: &[Seg], m: Matrix, px: Matrix) -> Option<[f32; 4]> {
        let tol = (TOLERANCE / scale_of(px).max(1e-6)).max(1e-5);
        let lines = flatten(segs, |p| apply(m, p), tol, &mut self.points)?;
        bounds(lines.iter().flat_map(|l| l.points.iter().copied()))
    }

    /// The bounds of what `node` draws (fills, not strokes), in the space `m` takes its user
    /// space to: as SVG's object bounding box for gradients, filters, clips and masks.
    fn bbox(&mut self, node: usize, m: Matrix) -> Option<[f32; 4]> {
        let doc = self.doc;
        let n = &doc.nodes[node];
        if self.depth >= MAX_DEPTH || self.visits == 0 || !self.charge(node) {
            return None;
        }
        self.visits -= 1;
        self.depth += 1;
        let b = match n.name.as_str() {
            name if SHAPES.contains(&name) => self.shape_segs(n).and_then(|s| self.segs_bbox(&s, m, m)),
            "svg" | "g" | "a" | "switch" => {
                let inner = if n.name == "svg" && node != doc.root { self.viewport(n, m) } else { m };
                let mut b = None;
                for c in n.elements() {
                    let cn = &doc.nodes[c];
                    if NOT_DRAWN.contains(&cn.name.as_str()) || cn.prop("display") == Some("none") {
                        continue;
                    }
                    let cb = self.bbox(c, mul(inner, cn.attr("transform").map_or(IDENTITY, parse_transform)));
                    b = union(b, cb);
                }
                b
            }
            "use" => match n.href().and_then(|id| doc.get(id)) {
                Some(t) if !self.using.contains(&t) && t != node => {
                    self.using.push(t);
                    let tn = &doc.nodes[t];
                    let at = mul(m, translate(self.len_x(n.attr("x")), self.len_y(n.attr("y"))));
                    let b = if tn.name == "symbol" || tn.name == "svg" {
                        let inner = mul(self.symbol_view(tn, n, at), tn.attr("transform").map_or(IDENTITY, parse_transform));
                        let mut b = None;
                        for c in tn.elements() {
                            let cb = self.bbox(c, mul(inner, doc.nodes[c].attr("transform").map_or(IDENTITY, parse_transform)));
                            b = union(b, cb);
                        }
                        b
                    } else {
                        self.bbox(t, mul(at, tn.attr("transform").map_or(IDENTITY, parse_transform)))
                    };
                    self.using.pop();
                    b
                }
                _ => None,
            },
            "text" => {
                let runs = self.text_runs(node, &Style::default());
                runs_bbox(&runs).and_then(|b| bounds([vec2(b[0], b[1]), vec2(b[2], b[1]), vec2(b[0], b[3]), vec2(b[2], b[3])].map(|p| apply(m, p))))
            }
            _ => None,
        };
        self.depth -= 1;
        b
    }

    /// Fills and strokes `lines` (in pixels) as `style` says: `bbox` is the shape's bounds in
    /// its user space `m`, for gradients.
    fn paint_lines(&mut self, lines: &[Polyline], bbox: Option<[f32; 4]>, m: Matrix, style: &Style, fillable: bool, out: &mut Canvas) {
        let fill = |r: &mut Self, out: &mut Canvas| {
            if !fillable || style.fill == Paint::None || style.fill_opacity <= 0.0 {
                return;
            }
            let Some(src) = r.source(&style.fill, style.color, bbox, m) else { return };
            let polys: Vec<&[Vec2]> = lines.iter().map(|l| l.points.as_slice()).collect();
            let cov = r.coverage(&polys, style.even_odd);
            paint(out, r.w, &cov, &src, style.fill_opacity);
        };
        let stroke = |r: &mut Self, out: &mut Canvas| {
            let width = style.stroke_width * scale_of(m);
            if style.stroke == Paint::None || style.stroke_opacity <= 0.0 || width.is_nan() || width <= 0.0 {
                return;
            }
            let Some(src) = r.source(&style.stroke, style.color, bbox, m) else { return };
            let Some(polys) = stroke_outline(lines, width, style.cap, style.join, style.miter, &mut r.stroke_points) else { return };
            // (In pieces, as one outline of very many polygons is more than the rasterizer takes)
            let mut cov = Cov::NONE;
            for chunk in polys.chunks(2048) {
                let part: Vec<&[Vec2]> = chunk.iter().map(Vec::as_slice).collect();
                cov = cov.union(r.coverage(&part, false));
            }
            paint(out, r.w, &cov, &src, style.stroke_opacity);
        };
        if style.stroke_first {
            stroke(self, out);
            fill(self, out);
        } else {
            fill(self, out);
            stroke(self, out);
        }
    }

    /// What a paint paints with: None for nothing.
    fn source(&mut self, p: &Paint, current: [f32; 4], bbox: Option<[f32; 4]>, m: Matrix) -> Option<Source> {
        match p {
            Paint::None => None,
            Paint::Color(c) => Some(Source::Solid(*c)),
            Paint::Current => Some(Source::Solid(current)),
            Paint::Url(id, fallback) => match self.doc.get(id) {
                Some(g) if matches!(self.doc.nodes[g].name.as_str(), "linearGradient" | "radialGradient") => self.gradient(g, bbox, m),
                _ => match **fallback {
                    Paint::Color(c) => Some(Source::Solid(c)),
                    Paint::Current => Some(Source::Solid(current)),
                    _ => None,
                },
            },
        }
    }

    fn gradient(&mut self, g: usize, bbox: Option<[f32; 4]>, m: Matrix) -> Option<Source> {
        let doc = self.doc;
        // It, then the gradients it takes what it doesn't say from
        let mut chain = vec![g];
        while let Some(next) = doc.nodes[*chain.last().unwrap()].href().and_then(|id| doc.get(id)) {
            if chain.contains(&next) || chain.len() > 16 || !matches!(doc.nodes[next].name.as_str(), "linearGradient" | "radialGradient") {
                break;
            }
            chain.push(next);
        }
        let attr = |k: &str| chain.iter().find_map(|&c| doc.nodes[c].attr(k));
        // (Read each time it paints: its own attributes, those it takes from, and every stop)
        let read: usize = chain.iter().map(|&c| doc.nodes[c].weight).sum();
        if !self.spend(read) {
            return None;
        }
        let stop_node = chain.iter().copied().find(|&c| doc.nodes[c].elements().any(|s| doc.nodes[s].name == "stop"))?;
        if !self.spend(doc.nodes[stop_node].elements().map(|s| doc.nodes[s].weight).sum()) {
            return None;
        }
        let mut stops: Vec<(f32, [f32; 4])> = Vec::new();
        for s in doc.nodes[stop_node].elements().map(|s| &doc.nodes[s]).filter(|s| s.name == "stop") {
            let off = s.attr("offset").and_then(opacity).unwrap_or(0.0).max(stops.last().map_or(0.0, |l| l.0));
            let mut c = match s.prop("stop-color") {
                Some("currentColor" | "currentcolor") => s.prop("color").and_then(color).unwrap_or([0.0, 0.0, 0.0, 1.0]),
                Some(v) => color(v).unwrap_or([0.0, 0.0, 0.0, 1.0]),
                None => [0.0, 0.0, 0.0, 1.0],
            };
            c[3] *= s.prop("stop-opacity").and_then(opacity).unwrap_or(1.0);
            stops.push((off, c));
        }
        if stops.len() == 1 {
            return Some(Source::Solid(stops[0].1));
        }
        let obb = attr("gradientUnits").map(str::trim) != Some("userSpaceOnUse");
        let units = if obb {
            let b = bbox?;
            let (w, h) = (b[2] - b[0], b[3] - b[1]);
            if !(w > 0.0 && h > 0.0) {
                return None;
            }
            [w, 0.0, 0.0, h, b[0], b[1]]
        } else {
            IDENTITY
        };
        let (vw, vh, diag) = (self.vp.0, self.vp.1, self.diag());
        let len = |k: &str, default: &str, r: f32| -> f32 {
            let v = attr(k).unwrap_or(default);
            if obb {
                let v = v.trim();
                match v.strip_suffix('%') {
                    Some(p) => p.trim().parse::<f32>().map(|p| p / 100.0).unwrap_or(0.0),
                    None => v.parse().unwrap_or(0.0),
                }
            } else {
                length(v, r, 16.0).unwrap_or(0.0)
            }
        };
        let radial = doc.nodes[g].name == "radialGradient";
        let p = if radial {
            let (cx, cy, r) = (len("cx", "50%", vw), len("cy", "50%", vh), len("r", "50%", diag));
            if r <= 0.0 {
                return Some(Source::Solid(stops[stops.len() - 1].1));
            }
            let (mut fx, mut fy) = (attr("fx").map_or(cx, |_| len("fx", "50%", vw)), attr("fy").map_or(cy, |_| len("fy", "50%", vh)));
            // (A focus outside the circle is put on its edge, as SVG 1.1 does)
            let d = vec2(fx - cx, fy - cy).length();
            if d > r * 0.999 {
                fx = cx + (fx - cx) * r * 0.999 / d;
                fy = cy + (fy - cy) * r * 0.999 / d;
            }
            [cx, cy, r, fx, fy]
        } else {
            [len("x1", "0%", vw), len("y1", "0%", vh), len("x2", "100%", vw), len("y2", "0%", vh), 0.0]
        };
        let gt = attr("gradientTransform").map_or(IDENTITY, parse_transform);
        let inv = invert(mul(m, mul(units, gt)))?;
        let spread = match attr("spreadMethod").map(str::trim) {
            Some("reflect") => 1,
            Some("repeat") => 2,
            _ => 0,
        };
        Some(Source::Gradient(Gradient { radial, inv, p, stops, spread }))
    }

    /// The coverage of `polys` (in pixels, y down), anti-aliased.
    fn coverage(&mut self, polys: &[&[Vec2]], even_odd: bool) -> Cov {
        let (w, h) = (self.w, self.h);
        if self.area == 0 {
            return Cov::NONE;
        }
        let (fw, fh) = (w as f32, h as f32);
        let mut o = Outline::default();
        for poly in polys {
            let p = clip_polygon(poly, [-1.0, -1.0, fw + 1.0, fh + 1.0]);
            if p.len() < 3 {
                continue;
            }
            o.segments.push(Segment::MoveTo(p[0].x, fh - p[0].y));
            o.segments.extend(p[1..].iter().map(|q| Segment::LineTo(q.x, fh - q.y)));
            o.segments.push(Segment::Close);
        }
        if o.segments.is_empty() {
            return Cov::NONE;
        }
        let mask = rasterize_filled(&o, 1.0, 0.0, if even_odd { FillRule::EvenOdd } else { FillRule::NonZero });
        // (At least a pixel each, so shapes that cover nothing end too)
        self.area = self.area.saturating_sub((mask.width as usize * mask.height as usize).max(1));
        // The mask's row 0 is at `top` (y up): from the top of the canvas, that's h - top
        let (mx0, my0) = (mask.left as i64, h as i64 - mask.top as i64);
        let (x0, y0) = (mx0.clamp(0, w as i64), my0.clamp(0, h as i64));
        let (x1, y1) = ((mx0 + mask.width as i64).clamp(0, w as i64), (my0 + mask.height as i64).clamp(0, h as i64));
        if x1 <= x0 || y1 <= y0 {
            return Cov::NONE;
        }
        let (cw, ch) = ((x1 - x0) as usize, (y1 - y0) as usize);
        let mut data = vec![0.0; cw * ch];
        for y in y0..y1 {
            for x in x0..x1 {
                let v = mask.data[((y - my0) * mask.width as i64 + x - mx0) as usize];
                data[(y - y0) as usize * cw + (x - x0) as usize] = f32::from(v) / 255.0;
            }
        }
        Cov { x0: x0 as usize, y0: y0 as usize, w: cw, h: ch, data }
    }

    /// The text of `node` (a `<text>`) as outlines in its user space, a run for each piece of
    /// text with the style it's drawn in.
    fn text_runs(&mut self, node: usize, style: &Style) -> Vec<(Vec<Seg>, Style)> {
        if self.font.is_none() {
            self.font = Some(Font::from_bytes(crate::text::DEFAULT_FONT, 0).ok());
        }
        let diag = self.diag();
        let Some(Some(font)) = self.font.as_ref() else { return Vec::new() };
        let mut t = TextLayout { font, runs: Vec::new(), pen: Vec2::ZERO, chunk_start: 0, chunk_x: 0.0, anchor: style.anchor, space_before: true, last_space: 0.0, work: self.work, points: self.points };
        t.walk(self.doc, node, style, diag, 0);
        // (A space at the very end isn't there: it would move text placed by its middle or end)
        t.pen.x -= t.last_space;
        t.end_chunk();
        let (work, points, runs) = (t.work, t.points, t.runs);
        // (Each piece of outline made is a point taken, here as when it's flattened)
        (self.points, self.work) = (points, work);
        if work == 0 {
            self.visits = 0;
        }
        runs.into_iter().map(|(segs, s, _)| (segs, s)).collect()
    }

    fn filter(&mut self, src: Canvas, f: usize, bbox: Option<[f32; 4]>, m: Matrix) -> Canvas {
        let doc = self.doc;
        let fnode = &doc.nodes[f];
        let obb = fnode.attr("filterUnits").map(str::trim) != Some("userSpaceOnUse");
        let frac = |k: &str, d: f32| fnode.attr(k).map_or(d, |v| v.trim().strip_suffix('%').map_or_else(|| v.trim().parse().unwrap_or(d), |p| p.trim().parse::<f32>().map_or(d, |p| p / 100.0)));
        let region = if obb {
            let Some(b) = bbox else { return self.blank() };
            let (bw, bh) = (b[2] - b[0], b[3] - b[1]);
            let (x, y) = (b[0] + frac("x", -0.1) * bw, b[1] + frac("y", -0.1) * bh);
            [x, y, x + frac("width", 1.2) * bw, y + frac("height", 1.2) * bh]
        } else {
            let (vw, vh) = self.vp;
            let l = |k: &str, d: &str, r: f32| length(fnode.attr(k).unwrap_or(d), r, 16.0).unwrap_or(0.0);
            let (x, y) = (l("x", "-10%", vw), l("y", "-10%", vh));
            [x, y, x + l("width", "120%", vw), y + l("height", "120%", vh)]
        };
        let Some(r) = bounds([vec2(region[0], region[1]), vec2(region[2], region[1]), vec2(region[0], region[3]), vec2(region[2], region[3])].map(|p| apply(m, p))) else { return self.blank() };
        let rect = [r[0].floor().max(0.0) as usize, r[1].floor().max(0.0) as usize, (r[2].ceil().max(0.0) as usize).min(self.w), (r[3].ceil().max(0.0) as usize).min(self.h)];
        let w = self.w;
        let crop = |mut c: Canvas| -> Canvas {
            for (i, p) in c.iter_mut().enumerate() {
                let (x, y) = (i % w, i / w);
                if x < rect[0] || x >= rect[2] || y < rect[1] || y >= rect[3] {
                    *p = [0.0; 4];
                }
            }
            c
        };
        let prim_obb = fnode.attr("primitiveUnits").map(str::trim) == Some("objectBoundingBox");
        let (bw, bh) = bbox.map_or((1.0, 1.0), |b| (b[2] - b[0], b[3] - b[1]));
        let (ux, uy) = if prim_obb { (bw, bh) } else { (1.0, 1.0) };
        let (sx, sy) = (m[0].hypot(m[1]), m[2].hypot(m[3]));
        let source = crop(src);
        // (Named results are kept only while memory has room for them: one left out is the last result instead)
        let room = self.most_alive.saturating_sub(self.alive + FILTER_SPARE);
        let mut results: HashMap<String, Canvas> = HashMap::new();
        let mut last: Option<Canvas> = None;
        let (cw, ch) = (self.w, self.h);
        for p in fnode.elements().map(|p| &doc.nodes[p]) {
            let input = |name: Option<&str>| -> Canvas {
                match name.map(str::trim) {
                    Some("SourceGraphic") => source.clone(),
                    Some("SourceAlpha") => source.iter().map(|p| [0.0, 0.0, 0.0, p[3]]).collect(),
                    Some(n) if results.contains_key(n) => results[n].clone(),
                    _ => last.clone().unwrap_or_else(|| source.clone()),
                }
            };
            let flood = |p: &Node| {
                let mut c = p.prop("flood-color").and_then(color).unwrap_or([0.0, 0.0, 0.0, 1.0]);
                c[3] *= p.prop("flood-opacity").and_then(opacity).unwrap_or(1.0);
                [c[0] * c[3], c[1] * c[3], c[2] * c[3], c[3]]
            };
            let std_dev = |p: &Node| {
                let s = p.attr("stdDeviation").map(numbers).unwrap_or_default();
                let (a, b) = (s.first().copied().unwrap_or(0.0), s.get(1).or(s.first()).copied().unwrap_or(0.0));
                (a.max(0.0) * ux * sx, b.max(0.0) * uy * sy)
            };
            let shift = |p: &Node| {
                let (dx, dy) = (p.attr("dx").and_then(|v| v.trim().parse::<f32>().ok()).unwrap_or(0.0) * ux, p.attr("dy").and_then(|v| v.trim().parse::<f32>().ok()).unwrap_or(0.0) * uy);
                (m[0] * dx + m[2] * dy, m[1] * dx + m[3] * dy)
            };
            let made = match p.name.as_str() {
                "feGaussianBlur" => {
                    let (a, b) = std_dev(p);
                    blur(input(p.attr("in")), cw, ch, a, b)
                }
                "feOffset" => {
                    let (dx, dy) = shift(p);
                    offset(&input(p.attr("in")), cw, ch, dx, dy)
                }
                "feFlood" => vec![flood(p); cw * ch],
                "feDropShadow" => {
                    let i = input(p.attr("in"));
                    let (a, b) = std_dev(p);
                    let (dx, dy) = shift(p);
                    let c = flood(p);
                    let shadow: Canvas = offset(&blur(i.iter().map(|q| [0.0, 0.0, 0.0, q[3]]).collect(), cw, ch, a, b), cw, ch, dx, dy).iter().map(|q| c.map(|v| v * q[3])).collect();
                    composite(&i, &shadow, "over", [0.0; 4])
                }
                "feMerge" => {
                    let mut acc: Canvas = vec![[0.0; 4]; cw * ch];
                    for k in p.elements().map(|k| &doc.nodes[k]).filter(|k| k.name == "feMergeNode") {
                        acc = composite(&input(k.attr("in")), &acc, "over", [0.0; 4]);
                    }
                    acc
                }
                "feComposite" => {
                    let k = ["k1", "k2", "k3", "k4"].map(|k| p.attr(k).and_then(|v| v.trim().parse().ok()).unwrap_or(0.0));
                    composite(&input(p.attr("in")), &input(p.attr("in2")), p.attr("operator").unwrap_or("over").trim(), k)
                }
                "feBlend" => blend(&input(p.attr("in")), &input(p.attr("in2")), p.attr("mode").unwrap_or("normal").trim()),
                "feColorMatrix" => color_matrix(input(p.attr("in")), p.attr("type").unwrap_or("matrix").trim(), p.attr("values")),
                _ => input(p.attr("in")),
            };
            let made = crop(made);
            if let Some(name) = p.attr("result").map(str::trim)
                && (results.len() < room || results.contains_key(name))
            {
                results.insert(name.to_string(), made.clone());
            }
            last = Some(made);
        }
        last.unwrap_or(source)
    }

    fn clip(&mut self, layer: &mut Canvas, c: usize, bbox: Option<[f32; 4]>, m: Matrix) {
        let doc = self.doc;
        let cn = &doc.nodes[c];
        let mut cm = mul(m, cn.attr("transform").map_or(IDENTITY, parse_transform));
        if cn.attr("clipPathUnits").map(str::trim) == Some("objectBoundingBox") {
            let Some(b) = bbox else {
                layer.fill([0.0; 4]);
                return;
            };
            cm = mul(cm, [b[2] - b[0], 0.0, 0.0, b[3] - b[1], b[0], b[1]]);
        }
        let mut cov = vec![0.0f32; self.w * self.h];
        let base = Style::default().inside(cn, self.diag());
        for k in cn.elements() {
            let mut k = k;
            let kn = &doc.nodes[k];
            if kn.prop("display") == Some("none") {
                continue;
            }
            if !self.charge(k) {
                break;
            }
            let mut km = mul(cm, kn.attr("transform").map_or(IDENTITY, parse_transform));
            let mut style = base.inside(kn, self.diag());
            // (A `use` in a clip path is of one shape or text)
            if kn.name == "use" {
                let Some(t) = kn.href().and_then(|id| doc.get(id)) else { continue };
                if !self.charge(t) {
                    break;
                }
                km = mul(mul(km, translate(self.len_x(kn.attr("x")), self.len_y(kn.attr("y")))), doc.nodes[t].attr("transform").map_or(IDENTITY, parse_transform));
                style = style.inside(&doc.nodes[t], self.diag());
                k = t;
            }
            let kn = &doc.nodes[k];
            if !style.visible {
                continue;
            }
            let segs: Vec<Vec<Seg>> = if SHAPES.contains(&kn.name.as_str()) {
                self.shape_segs(kn).into_iter().collect()
            } else if kn.name == "text" {
                self.text_runs(k, &style).into_iter().map(|(s, _)| s).collect()
            } else {
                continue;
            };
            for s in segs {
                let Some(lines) = flatten(&s, |p| apply(km, p), TOLERANCE, &mut self.points) else { continue };
                let polys: Vec<&[Vec2]> = lines.iter().map(|l| l.points.as_slice()).collect();
                let part = self.coverage(&polys, style.clip_even_odd && kn.name != "text");
                for y in part.y0..part.y0 + part.h {
                    for x in part.x0..part.x0 + part.w {
                        let c = &mut cov[y * self.w + x];
                        *c = c.max(part.at(x, y));
                    }
                }
            }
        }
        for (p, c) in layer.iter_mut().zip(cov) {
            *p = p.map(|v| v * c);
        }
    }

    fn mask(&mut self, layer: &mut Canvas, k: usize, bbox: Option<[f32; 4]>, m: Matrix) {
        let doc = self.doc;
        let kn = &doc.nodes[k];
        let obb = kn.attr("maskUnits").map(str::trim) != Some("userSpaceOnUse");
        let content_obb = kn.attr("maskContentUnits").map(str::trim) == Some("objectBoundingBox");
        let region = if obb {
            let Some(b) = bbox else {
                layer.fill([0.0; 4]);
                return;
            };
            let (bw, bh) = (b[2] - b[0], b[3] - b[1]);
            let frac = |k: &str, d: f32| kn.attr(k).map_or(d, |v| v.trim().strip_suffix('%').map_or_else(|| v.trim().parse().unwrap_or(d), |p| p.trim().parse::<f32>().map_or(d, |p| p / 100.0)));
            let (x, y) = (b[0] + frac("x", -0.1) * bw, b[1] + frac("y", -0.1) * bh);
            [x, y, x + frac("width", 1.2) * bw, y + frac("height", 1.2) * bh]
        } else {
            let (vw, vh) = self.vp;
            let l = |k: &str, d: &str, r: f32| length(kn.attr(k).unwrap_or(d), r, 16.0).unwrap_or(0.0);
            let (x, y) = (l("x", "-10%", vw), l("y", "-10%", vh));
            [x, y, x + l("width", "120%", vw), y + l("height", "120%", vh)]
        };
        let cm = match (content_obb, bbox) {
            (true, Some(b)) => mul(m, [b[2] - b[0], 0.0, 0.0, b[3] - b[1], b[0], b[1]]),
            _ => m,
        };
        let mut canvas = self.blank();
        let style = Style::default().inside(kn, self.diag());
        self.depth += 1;
        self.alive += 1;
        for c in kn.elements() {
            self.render(c, cm, &style, &mut canvas);
        }
        self.alive -= 1;
        self.depth -= 1;
        let inv = invert(m);
        let alpha = kn.prop("mask-type") == Some("alpha");
        for (i, (p, q)) in layer.iter_mut().zip(canvas).enumerate() {
            let at = inv.map(|inv| apply(inv, vec2((i % self.w) as f32 + 0.5, (i / self.w) as f32 + 0.5)));
            let inside = at.is_some_and(|a| a.x >= region[0] && a.x <= region[2] && a.y >= region[1] && a.y <= region[3]);
            let v = if !inside {
                0.0
            } else if alpha {
                q[3]
            } else {
                0.2125 * q[0] + 0.7154 * q[1] + 0.0721 * q[2]
            };
            *p = p.map(|c| c * v);
        }
    }
}

/// Paints `src` where `cov` covers, `alpha` as clear, over what's there.
fn paint(out: &mut Canvas, w: usize, cov: &Cov, src: &Source, alpha: f32) {
    for y in cov.y0..cov.y0 + cov.h {
        for x in cov.x0..cov.x0 + cov.w {
            let c = cov.data[(y - cov.y0) * cov.w + x - cov.x0];
            if c <= 0.0 {
                continue;
            }
            let s = src.at(x as f32 + 0.5, y as f32 + 0.5);
            let a = s[3] * alpha * c;
            if a <= 0.0 {
                continue;
            }
            let d = &mut out[y * w + x];
            for i in 0..3 {
                d[i] = s[i] * a + d[i] * (1.0 - a);
            }
            d[3] = a + d[3] * (1.0 - a);
        }
    }
}

fn bounds(points: impl IntoIterator<Item = Vec2>) -> Option<[f32; 4]> {
    let mut b: Option<[f32; 4]> = None;
    for p in points {
        if !(p.x.is_finite() && p.y.is_finite()) {
            continue;
        }
        b = Some(match b {
            None => [p.x, p.y, p.x, p.y],
            Some(b) => [b[0].min(p.x), b[1].min(p.y), b[2].max(p.x), b[3].max(p.y)],
        });
    }
    b
}

fn union(a: Option<[f32; 4]>, b: Option<[f32; 4]>) -> Option<[f32; 4]> {
    match (a, b) {
        (Some(a), Some(b)) => Some([a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]),
        (a, None) => a,
        (None, b) => b,
    }
}

fn runs_bbox(runs: &[(Vec<Seg>, Style)]) -> Option<[f32; 4]> {
    let mut b = None;
    for (segs, _) in runs {
        let mut budget = MAX_POINTS;
        if let Some(lines) = flatten(segs, |p| p, 0.05, &mut budget) {
            b = union(b, bounds(lines.iter().flat_map(|l| l.points.iter().copied())));
        }
    }
    b
}

/// The outline of `lines` stroked `width` wide (in pixels): polygons all turning the same way,
/// whose union (non-zero) is the stroke. None when it needs more points than `budget` has.
fn stroke_outline(lines: &[Polyline], width: f32, cap: Cap, join: Join, miter: f32, budget: &mut usize) -> Option<Vec<Vec<Vec2>>> {
    let r = width * 0.5;
    if !(r > 0.0 && r.is_finite()) {
        return Some(Vec::new());
    }
    let sides = ((std::f32::consts::PI / (1.0 - TOLERANCE.min(r * 0.9) / r).acos()).ceil() as usize).clamp(8, 96);
    let mut out: Vec<Vec<Vec2>> = Vec::new();
    let mut used = 0usize;
    let mut push = |p: Vec<Vec2>, out: &mut Vec<Vec<Vec2>>| -> Option<()> {
        used += p.len();
        if used > *budget {
            return None;
        }
        out.push(ccw(p));
        Some(())
    };
    let circle = |c: Vec2| -> Vec<Vec2> {
        (0..sides).map(|i| {
            let (s, co) = (i as f32 / sides as f32 * std::f32::consts::TAU).sin_cos();
            c + vec2(co, s) * r
        }).collect()
    };
    let unit = |d: Vec2| {
        let l = d.length();
        if l > 1e-9 { d * (1.0 / l) } else { Vec2::ZERO }
    };
    let perp = |d: Vec2| vec2(-d.y, d.x);
    for l in lines {
        let p = &l.points;
        if p.is_empty() {
            continue;
        }
        // (A subpath of one point draws a dot with round or square caps)
        if p.len() == 1 {
            match cap {
                Cap::Round => push(circle(p[0]), &mut out)?,
                Cap::Square => push(vec![p[0] + vec2(-r, -r), p[0] + vec2(r, -r), p[0] + vec2(r, r), p[0] + vec2(-r, r)], &mut out)?,
                Cap::Butt => {}
            }
            continue;
        }
        let closed = l.closed && p.len() > 2;
        let n = p.len();
        let segs = if closed { n } else { n - 1 };
        for i in 0..segs {
            let (a, b) = (p[i], p[(i + 1) % n]);
            let d = unit(b - a);
            if d == Vec2::ZERO {
                continue;
            }
            let s = perp(d) * r;
            push(vec![a + s, b + s, b - s, a - s], &mut out)?;
        }
        let joins: Vec<usize> = if closed { (0..n).collect() } else { (1..n - 1).collect() };
        for i in joins {
            let v = p[i];
            let din = unit(v - p[(i + n - 1) % n]);
            let dout = unit(p[(i + 1) % n] - v);
            if din == Vec2::ZERO || dout == Vec2::ZERO {
                continue;
            }
            let cross = din.x * dout.y - din.y * dout.x;
            let dot = din.x * dout.x + din.y * dout.y;
            if cross.abs() < 1e-6 && dot > 0.0 {
                continue;
            }
            let side = if cross > 0.0 { -1.0 } else { 1.0 };
            let (a, b) = (v + perp(din) * (side * r), v + perp(dout) * (side * r));
            let half_cos = ((1.0 + dot) / 2.0).max(0.0).sqrt();
            // (A turn so slight a round join would stray less than a fraction of a pixel from
            // the bevel's corner is drawn as the bevel)
            let slight = r * (1.0 - half_cos.min(1.0)) < 0.05;
            match join {
                Join::Round if !slight => push(circle(v), &mut out)?,
                Join::Miter if half_cos > 1e-6 && 1.0 / half_cos <= miter => {
                    let mid = unit(perp(din) + perp(dout)) * (side * r / half_cos);
                    push(vec![v, a, v + mid, b], &mut out)?;
                }
                _ => push(vec![v, a, b], &mut out)?,
            }
        }
        if !closed {
            for (end, next) in [(p[0], p[1]), (p[n - 1], p[n - 2])] {
                let d = unit(end - next);
                match cap {
                    Cap::Round => push(circle(end), &mut out)?,
                    Cap::Square if d != Vec2::ZERO => {
                        let s = perp(d) * r;
                        push(vec![end + s, end + s + d * r, end - s + d * r, end - s], &mut out)?;
                    }
                    _ => {}
                }
            }
        }
    }
    *budget -= used;
    Some(out)
}

/// The `font-weight` drawn bold from, how much of the size that thickens each glyph by, and how
/// far italic leans across for each unit up: as Fabric Text draws them from a face with neither.
const BOLD_FROM: f32 = 600.0;
const THICKEN: f32 = 0.04;
const SLANT: f32 = 0.2;

/// Lays text out as outlines.
struct TextLayout<'f> {
    font: &'f Font,
    /// Each run: its outline, style, and the chunk (line placed by `x`/`y`) it's in.
    runs: Vec<(Vec<Seg>, Style, usize)>,
    pen: Vec2,
    chunk_start: usize,
    chunk_x: f32,
    anchor: f32,
    /// Whether what's before is a space (or the text's start), so another one isn't kept, and how
    /// wide that space is.
    space_before: bool,
    last_space: f32,
    /// The renderer's work and points left (`Renderer::work`, `Renderer::points`), taken from as
    /// tspans are read and outlines made: past them, the text left isn't laid out.
    work: usize,
    points: usize,
}

impl TextLayout<'_> {
    /// Moves the runs of the chunk ending here by its anchor.
    fn end_chunk(&mut self) {
        let shift = -(self.pen.x - self.chunk_x) * self.anchor;
        if shift != 0.0 {
            for (segs, _, _) in &mut self.runs[self.chunk_start..] {
                let mv = |p: Vec2| vec2(p.x + shift, p.y);
                for s in segs.iter_mut() {
                    *s = match *s {
                        Seg::Move(p) => Seg::Move(mv(p)),
                        Seg::Line(p) => Seg::Line(mv(p)),
                        Seg::Quad(a, b) => Seg::Quad(mv(a), mv(b)),
                        Seg::Cubic(a, b, c) => Seg::Cubic(mv(a), mv(b), mv(c)),
                        Seg::Close => Seg::Close,
                    };
                }
            }
        }
        self.chunk_start = self.runs.len();
    }

    fn walk(&mut self, doc: &Doc, node: usize, style: &Style, diag: f32, depth: usize) {
        let n = &doc.nodes[node];
        let first = |k: &str| n.attr(k).map(numbers).and_then(|v| v.first().copied());
        let (x, y) = (first("x"), first("y"));
        if x.is_some() || y.is_some() {
            self.end_chunk();
            self.last_space = 0.0;
            self.pen = vec2(x.unwrap_or(self.pen.x), y.unwrap_or(self.pen.y));
            self.chunk_x = self.pen.x;
            self.anchor = style.anchor;
        }
        self.pen += vec2(first("dx").unwrap_or(0.0), first("dy").unwrap_or(0.0));
        for c in &n.children {
            match c {
                Child::Text(t) => {
                    let mut s = String::new();
                    for ch in t.chars() {
                        let ch = if ch.is_whitespace() { ' ' } else { ch };
                        if ch == ' ' && if s.is_empty() { self.space_before } else { s.ends_with(' ') } {
                            continue;
                        }
                        s.push(ch);
                    }
                    if s.is_empty() {
                        continue;
                    }
                    self.space_before = s.ends_with(' ');
                    let k = style.font_size / f32::from(self.font.units_per_em().max(1));
                    let em = f32::from(self.font.units_per_em());
                    let slant = if style.italic { SLANT } else { 0.0 };
                    let bold = if style.weight >= BOLD_FROM { em * THICKEN } else { 0.0 };
                    // (Drawn again a little to the right, as Fabric Text thickens a face with no bold)
                    let shifts: &[f32] = if bold > 0.0 && style.stroke == Paint::None { &[0.0, bold] } else { &[0.0] };
                    let mut segs = Vec::new();
                    for ch in s.chars() {
                        if self.points == 0 {
                            break;
                        }
                        let g = self.font.glyph_index(ch);
                        self.points -= 1;
                        if let Some(o) = self.font.outline(g) {
                            self.points = self.points.saturating_sub(o.segments.len() * shifts.len());
                            for (shift, seg) in shifts.iter().flat_map(|shift| o.segments.iter().map(move |seg| (shift, seg))) {
                                let at = |x: f32, y: f32| vec2(self.pen.x + (x + y * slant + shift) * k, self.pen.y - y * k);
                                segs.push(match *seg {
                                    Segment::MoveTo(x, y) => Seg::Move(at(x, y)),
                                    Segment::LineTo(x, y) => Seg::Line(at(x, y)),
                                    Segment::QuadTo(a, b, x, y) => Seg::Quad(at(a, b), at(x, y)),
                                    Segment::CubicTo(a, b, c, d, x, y) => Seg::Cubic(at(a, b), at(c, d), at(x, y)),
                                    Segment::Close => Seg::Close,
                                });
                            }
                        }
                        let advance = (self.font.advance(g) + bold) * k;
                        self.last_space = if ch == ' ' { advance } else { 0.0 };
                        self.pen.x += advance;
                    }
                    let chunk = self.chunk_start;
                    // (`fill-rule` isn't text's: its outlines overlap)
                    self.runs.push((segs, Style { even_odd: false, ..style.clone() }, chunk));
                }
                Child::El(c) => {
                    let cn = &doc.nodes[*c];
                    if !matches!(cn.name.as_str(), "tspan" | "a" | "textPath") || cn.prop("display") == Some("none") || depth + 1 >= MAX_DEPTH {
                        continue;
                    }
                    let Some(left) = self.work.checked_sub(cn.weight) else {
                        self.work = 0;
                        return;
                    };
                    self.work = left;
                    let s = style.inside(cn, diag);
                    self.walk(doc, *c, &s, diag, depth + 1);
                }
            }
        }
    }
}

// ---- Filter primitives (premultiplied) ----

/// A Gaussian blur, `sx` and `sy` pixels standard deviation: as three box blurs, as SVG suggests,
/// for 2 or more; exactly below.
fn blur(mut c: Canvas, w: usize, h: usize, sx: f32, sy: f32) -> Canvas {
    let pass = |c: &mut Canvas, s: f32, horizontal: bool| {
        if s.is_nan() || s <= 0.0 || !s.is_finite() {
            return;
        }
        let (len, lines) = if horizontal { (w, h) } else { (h, w) };
        let at = |line: usize, i: usize| if horizontal { line * w + i } else { i * w + line };
        let mut buf = vec![[0.0f32; 4]; len];
        let mut tmp = vec![[0.0f32; 4]; len];
        for line in 0..lines {
            for (i, b) in buf.iter_mut().enumerate() {
                *b = c[at(line, i)];
            }
            if s < 2.0 {
                let r = (s * 3.0).ceil() as isize;
                let k: Vec<f32> = (-r..=r).map(|i| (-(i * i) as f32 / (2.0 * s * s)).exp()).collect();
                let sum: f32 = k.iter().sum();
                for (i, t) in tmp.iter_mut().enumerate() {
                    let mut acc = [0.0; 4];
                    for (j, kw) in k.iter().enumerate() {
                        let src = i as isize + j as isize - r;
                        if (0..len as isize).contains(&src) {
                            let v = buf[src as usize];
                            for q in 0..4 {
                                acc[q] += v[q] * kw / sum;
                            }
                        }
                    }
                    *t = acc;
                }
                std::mem::swap(&mut buf, &mut tmp);
            } else {
                let d = ((s * 3.0 * (2.0 * std::f32::consts::PI).sqrt() / 4.0) + 0.5).floor().max(1.0) as usize;
                let boxes = if d % 2 == 1 { [(d / 2, d / 2); 3] } else { [(d / 2, d / 2 - 1), (d / 2 - 1, d / 2), (d / 2, d / 2)] };
                for (left, right) in boxes {
                    box_line(&buf, &mut tmp, left, right);
                    std::mem::swap(&mut buf, &mut tmp);
                }
            }
            for (i, b) in buf.iter().enumerate() {
                c[at(line, i)] = *b;
            }
        }
    };
    pass(&mut c, sx, true);
    pass(&mut c, sy, false);
    c
}

/// Each of `out` the average of `src` from `left` before it to `right` after (none past the ends).
fn box_line(src: &[[f32; 4]], out: &mut [[f32; 4]], left: usize, right: usize) {
    let n = src.len();
    let k = 1.0 / (left + right + 1) as f32;
    let mut sum = [0.0f32; 4];
    for v in src.iter().take(right.min(n)) {
        for q in 0..4 {
            sum[q] += v[q];
        }
    }
    for i in 0..n {
        if i + right < n {
            for q in 0..4 {
                sum[q] += src[i + right][q];
            }
        }
        if i > left {
            for q in 0..4 {
                sum[q] -= src[i - left - 1][q];
            }
        }
        out[i] = sum.map(|v| (v * k).max(0.0));
    }
}

/// Moved `dx`, `dy` pixels (to the nearest).
fn offset(c: &Canvas, w: usize, h: usize, dx: f32, dy: f32) -> Canvas {
    // (No further than off the canvas: a move past what an isize holds overflowed taking it from a pixel's place)
    let (dx, dy) = (dx.round().clamp(-(w as f32), w as f32) as isize, dy.round().clamp(-(h as f32), h as f32) as isize);
    let mut out = vec![[0.0; 4]; w * h];
    for y in 0..h as isize {
        let sy = y - dy;
        if !(0..h as isize).contains(&sy) {
            continue;
        }
        for x in 0..w as isize {
            let sx = x - dx;
            if (0..w as isize).contains(&sx) {
                out[(y as usize) * w + x as usize] = c[(sy as usize) * w + sx as usize];
            }
        }
    }
    out
}

/// `a` composited with `b` by `op` (Porter and Duff's, or `arithmetic` with `k`).
fn composite(a: &Canvas, b: &Canvas, op: &str, k: [f32; 4]) -> Canvas {
    a.iter()
        .zip(b)
        .map(|(s, d)| {
            let (sa, da) = (s[3], d[3]);
            let mix = |fs: f32, fd: f32| [0, 1, 2, 3].map(|i| s[i] * fs + d[i] * fd);
            match op {
                "in" => mix(da, 0.0),
                "out" => mix(1.0 - da, 0.0),
                "atop" => mix(da, 1.0 - sa),
                "xor" => mix(1.0 - da, 1.0 - sa),
                "arithmetic" => {
                    let r = |i: usize| (k[0] * s[i] * d[i] + k[1] * s[i] + k[2] * d[i] + k[3]).clamp(0.0, 1.0);
                    let a = r(3);
                    [r(0).min(a), r(1).min(a), r(2).min(a), a]
                }
                _ => mix(1.0, 1.0 - sa),
            }
        })
        .collect()
}

/// `a` over `b`, blended by `mode`.
fn blend(a: &Canvas, b: &Canvas, mode: &str) -> Canvas {
    a.iter()
        .zip(b)
        .map(|(s, d)| {
            let (sa, da) = (s[3], d[3]);
            let c = |i: usize| -> f32 {
                let (cs, cd) = (s[i], d[i]);
                match mode {
                    "multiply" => cs * (1.0 - da) + cd * (1.0 - sa) + cs * cd,
                    "screen" => cs + cd - cs * cd,
                    "darken" => (cs * (1.0 - da) + cd).min(cd * (1.0 - sa) + cs),
                    "lighten" => (cs * (1.0 - da) + cd).max(cd * (1.0 - sa) + cs),
                    _ => cs + cd * (1.0 - sa),
                }
            };
            [c(0), c(1), c(2), sa + da * (1.0 - sa)]
        })
        .collect()
}

/// `feColorMatrix`, on colours not premultiplied.
fn color_matrix(mut c: Canvas, kind: &str, values: Option<&str>) -> Canvas {
    let v = values.map(numbers).unwrap_or_default();
    let m: [f32; 20] = match kind {
        "saturate" => {
            let s = v.first().copied().unwrap_or(1.0);
            [0.213 + 0.787 * s, 0.715 - 0.715 * s, 0.072 - 0.072 * s, 0.0, 0.0, 0.213 - 0.213 * s, 0.715 + 0.285 * s, 0.072 - 0.072 * s, 0.0, 0.0, 0.213 - 0.213 * s, 0.715 - 0.715 * s, 0.072 + 0.928 * s, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0]
        }
        "hueRotate" => {
            let (sn, cs) = v.first().copied().unwrap_or(0.0).to_radians().sin_cos();
            [
                0.213 + cs * 0.787 - sn * 0.213, 0.715 - cs * 0.715 - sn * 0.715, 0.072 - cs * 0.072 + sn * 0.928, 0.0, 0.0,
                0.213 - cs * 0.213 + sn * 0.143, 0.715 + cs * 0.285 + sn * 0.140, 0.072 - cs * 0.072 - sn * 0.283, 0.0, 0.0,
                0.213 - cs * 0.213 - sn * 0.787, 0.715 - cs * 0.715 + sn * 0.715, 0.072 + cs * 0.928 + sn * 0.072, 0.0, 0.0,
                0.0, 0.0, 0.0, 1.0, 0.0,
            ]
        }
        "luminanceToAlpha" => {
            let mut m = [0.0; 20];
            m[15..18].copy_from_slice(&[0.2125, 0.7154, 0.0721]);
            m
        }
        _ if v.len() == 20 => v.try_into().unwrap_or([0.0; 20]),
        _ => return c,
    };
    for p in &mut c {
        let a = p[3];
        let s = if a > 0.0 { [p[0] / a, p[1] / a, p[2] / a, a] } else { [0.0; 4] };
        let row = |r: usize| (m[r * 5] * s[0] + m[r * 5 + 1] * s[1] + m[r * 5 + 2] * s[2] + m[r * 5 + 3] * s[3] + m[r * 5 + 4]).clamp(0.0, 1.0);
        let na = row(3);
        *p = [row(0) * na, row(1) * na, row(2) * na, na];
    }
    c
}

/// CSS's named colours, by name, as 0xRRGGBB.
const NAMED: [(&str, u32); 148] = [
    ("aliceblue", 0xf0f8ff), ("antiquewhite", 0xfaebd7), ("aqua", 0x00ffff), ("aquamarine", 0x7fffd4), ("azure", 0xf0ffff), ("beige", 0xf5f5dc), ("bisque", 0xffe4c4), ("black", 0x000000),
    ("blanchedalmond", 0xffebcd), ("blue", 0x0000ff), ("blueviolet", 0x8a2be2), ("brown", 0xa52a2a), ("burlywood", 0xdeb887), ("cadetblue", 0x5f9ea0), ("chartreuse", 0x7fff00), ("chocolate", 0xd2691e),
    ("coral", 0xff7f50), ("cornflowerblue", 0x6495ed), ("cornsilk", 0xfff8dc), ("crimson", 0xdc143c), ("cyan", 0x00ffff), ("darkblue", 0x00008b), ("darkcyan", 0x008b8b), ("darkgoldenrod", 0xb8860b),
    ("darkgray", 0xa9a9a9), ("darkgreen", 0x006400), ("darkgrey", 0xa9a9a9), ("darkkhaki", 0xbdb76b), ("darkmagenta", 0x8b008b), ("darkolivegreen", 0x556b2f), ("darkorange", 0xff8c00), ("darkorchid", 0x9932cc),
    ("darkred", 0x8b0000), ("darksalmon", 0xe9967a), ("darkseagreen", 0x8fbc8f), ("darkslateblue", 0x483d8b), ("darkslategray", 0x2f4f4f), ("darkslategrey", 0x2f4f4f), ("darkturquoise", 0x00ced1), ("darkviolet", 0x9400d3),
    ("deeppink", 0xff1493), ("deepskyblue", 0x00bfff), ("dimgray", 0x696969), ("dimgrey", 0x696969), ("dodgerblue", 0x1e90ff), ("firebrick", 0xb22222), ("floralwhite", 0xfffaf0), ("forestgreen", 0x228b22),
    ("fuchsia", 0xff00ff), ("gainsboro", 0xdcdcdc), ("ghostwhite", 0xf8f8ff), ("gold", 0xffd700), ("goldenrod", 0xdaa520), ("gray", 0x808080), ("green", 0x008000), ("greenyellow", 0xadff2f),
    ("grey", 0x808080), ("honeydew", 0xf0fff0), ("hotpink", 0xff69b4), ("indianred", 0xcd5c5c), ("indigo", 0x4b0082), ("ivory", 0xfffff0), ("khaki", 0xf0e68c), ("lavender", 0xe6e6fa),
    ("lavenderblush", 0xfff0f5), ("lawngreen", 0x7cfc00), ("lemonchiffon", 0xfffacd), ("lightblue", 0xadd8e6), ("lightcoral", 0xf08080), ("lightcyan", 0xe0ffff), ("lightgoldenrodyellow", 0xfafad2), ("lightgray", 0xd3d3d3),
    ("lightgreen", 0x90ee90), ("lightgrey", 0xd3d3d3), ("lightpink", 0xffb6c1), ("lightsalmon", 0xffa07a), ("lightseagreen", 0x20b2aa), ("lightskyblue", 0x87cefa), ("lightslategray", 0x778899), ("lightslategrey", 0x778899),
    ("lightsteelblue", 0xb0c4de), ("lightyellow", 0xffffe0), ("lime", 0x00ff00), ("limegreen", 0x32cd32), ("linen", 0xfaf0e6), ("magenta", 0xff00ff), ("maroon", 0x800000), ("mediumaquamarine", 0x66cdaa),
    ("mediumblue", 0x0000cd), ("mediumorchid", 0xba55d3), ("mediumpurple", 0x9370db), ("mediumseagreen", 0x3cb371), ("mediumslateblue", 0x7b68ee), ("mediumspringgreen", 0x00fa9a), ("mediumturquoise", 0x48d1cc), ("mediumvioletred", 0xc71585),
    ("midnightblue", 0x191970), ("mintcream", 0xf5fffa), ("mistyrose", 0xffe4e1), ("moccasin", 0xffe4b5), ("navajowhite", 0xffdead), ("navy", 0x000080), ("oldlace", 0xfdf5e6), ("olive", 0x808000),
    ("olivedrab", 0x6b8e23), ("orange", 0xffa500), ("orangered", 0xff4500), ("orchid", 0xda70d6), ("palegoldenrod", 0xeee8aa), ("palegreen", 0x98fb98), ("paleturquoise", 0xafeeee), ("palevioletred", 0xdb7093),
    ("papayawhip", 0xffefd5), ("peachpuff", 0xffdab9), ("peru", 0xcd853f), ("pink", 0xffc0cb), ("plum", 0xdda0dd), ("powderblue", 0xb0e0e6), ("purple", 0x800080), ("rebeccapurple", 0x663399),
    ("red", 0xff0000), ("rosybrown", 0xbc8f8f), ("royalblue", 0x4169e1), ("saddlebrown", 0x8b4513), ("salmon", 0xfa8072), ("sandybrown", 0xf4a460), ("seagreen", 0x2e8b57), ("seashell", 0xfff5ee),
    ("sienna", 0xa0522d), ("silver", 0xc0c0c0), ("skyblue", 0x87ceeb), ("slateblue", 0x6a5acd), ("slategray", 0x708090), ("slategrey", 0x708090), ("snow", 0xfffafa), ("springgreen", 0x00ff7f),
    ("steelblue", 0x4682b4), ("tan", 0xd2b48c), ("teal", 0x008080), ("thistle", 0xd8bfd8), ("tomato", 0xff6347), ("turquoise", 0x40e0d0), ("violet", 0xee82ee), ("wheat", 0xf5deb3),
    ("white", 0xffffff), ("whitesmoke", 0xf5f5f5), ("yellow", 0xffff00), ("yellowgreen", 0x9acd32),
];

#[cfg(test)]
mod tests {
    use super::*;

    /// `svg` drawn `px` square, RGBA.
    fn draw(svg: &str, px: u32) -> Vec<u8> {
        rasterize(svg, px, px).expect("drawn").rgba
    }

    fn pixel(rgba: &[u8], px: u32, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * px + x) * 4) as usize;
        [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
    }

    #[test]
    fn svg_fill_colours_come_out_as_given() {
        let rgba = draw(r##"<svg viewBox="0 0 30 10"><rect width="10" height="10" fill="#1a3d8f"/><rect x="10" width="10" height="10" style="fill: rgb(255, 128, 0)"/><rect x="20" width="10" height="10" fill="rebeccapurple"/></svg>"##, 30);
        assert_eq!(pixel(&rgba, 30, 5, 15), [0x1a, 0x3d, 0x8f, 255]);
        assert_eq!(pixel(&rgba, 30, 15, 15), [255, 128, 0, 255]);
        assert_eq!(pixel(&rgba, 30, 25, 15), [0x66, 0x33, 0x99, 255]);
        // (Outside the view box's height, centered, nothing)
        assert_eq!(pixel(&rgba, 30, 5, 2)[3], 0);
    }

    #[test]
    fn svg_gradient_pixels_lie_between_their_stops() {
        let svg = r##"<svg viewBox="0 0 100 100"><defs><linearGradient id="g"><stop offset="0" stop-color="#ff0000"/><stop offset="1" stop-color="#0000ff"/></linearGradient></defs><rect width="100" height="100" fill="url(#g)"/></svg>"##;
        let rgba = draw(svg, 100);
        let [r0, _, b0, _] = pixel(&rgba, 100, 2, 50);
        let [r1, _, b1, a1] = pixel(&rgba, 100, 50, 50);
        let [r2, _, b2, _] = pixel(&rgba, 100, 97, 50);
        assert!(r0 > 240 && b0 < 15, "red at the start: {r0} {b0}");
        assert!(r2 < 15 && b2 > 240, "blue at the end: {r2} {b2}");
        assert!((100..156).contains(&r1) && (100..156).contains(&b1) && a1 == 255, "between in the middle: {r1} {b1}");
        // A radial one in user space: its centre its first stop, its edge its last
        let radial = r##"<svg viewBox="0 0 100 100"><radialGradient id="r" gradientUnits="userSpaceOnUse" cx="50" cy="50" r="50"><stop offset="0" stop-color="#fff"/><stop offset="1" stop-color="#000"/></radialGradient><rect width="100" height="100" fill="url(#r)"/></svg>"##;
        let rgba = draw(radial, 100);
        let (centre, mid, edge) = (pixel(&rgba, 100, 50, 50)[0], pixel(&rgba, 100, 75, 50)[0], pixel(&rgba, 100, 99, 50)[0]);
        assert!(centre > 245 && edge < 15 && (100..156).contains(&mid), "{centre} {mid} {edge}");
    }

    #[test]
    fn svg_stop_opacity_gives_partial_alpha() {
        let svg = r##"<svg viewBox="0 0 10 10"><linearGradient id="g"><stop offset="0" stop-color="#00ff00" stop-opacity=".4"/><stop offset="1" stop-color="#00ff00" stop-opacity=".4"/></linearGradient><rect width="10" height="10" fill="url(#g)"/></svg>"##;
        let p = pixel(&draw(svg, 10), 10, 5, 5);
        assert_eq!([p[0], p[1], p[2]], [0, 255, 0], "its colour, not premultiplied");
        assert!((100..105).contains(&p[3]), "alpha 0.4: {}", p[3]);
        // And fill-opacity, opacity of a group, and stroke-opacity multiply in
        let p = pixel(&draw(r##"<svg viewBox="0 0 10 10"><g opacity=".5"><rect width="10" height="10" fill="red" fill-opacity=".5"/></g></svg>"##, 10), 10, 5, 5);
        assert_eq!([p[0], p[1], p[2]], [255, 0, 0]);
        assert!((62..66).contains(&p[3]), "alpha 0.25: {}", p[3]);
    }

    #[test]
    fn svg_transforms_move_shapes() {
        let svg = |t: &str| format!(r##"<svg viewBox="0 0 100 100"><g transform="{t}"><rect width="20" height="20" fill="blue"/></g></svg>"##);
        let plain = draw(&svg(""), 100);
        assert_eq!(pixel(&plain, 100, 10, 10)[3], 255);
        let moved = draw(&svg("translate(9 9) scale(2)"), 100);
        assert_eq!(pixel(&moved, 100, 5, 5)[3], 0, "not where it was");
        assert_eq!(pixel(&moved, 100, 40, 40), [0, 0, 255, 255], "where it was moved to, twice the size");
        assert_eq!(pixel(&moved, 100, 52, 52)[3], 0, "and no further");
        let turned = draw(&svg("rotate(90 50 50)"), 100);
        assert_eq!(pixel(&turned, 100, 90, 10)[3], 255, "turned round the middle to the top right");
        assert_eq!(pixel(&turned, 100, 10, 10)[3], 0);
    }

    #[test]
    fn svg_blur_spreads_alpha_past_the_shapes_edge() {
        let svg = |filter: &str| format!(r##"<svg viewBox="0 0 100 100"><filter id="f"><feGaussianBlur stdDeviation="4"/></filter><rect x="30" y="30" width="40" height="40" fill="black" {filter}/></svg>"##);
        let sharp = draw(&svg(""), 100);
        let soft = draw(&svg(r#"filter="url(#f)""#), 100);
        assert_eq!(pixel(&sharp, 100, 26, 50)[3], 0);
        let outside = pixel(&soft, 100, 26, 50)[3];
        assert!(outside > 10 && outside < 128, "alpha past the edge: {outside}");
        assert!(pixel(&soft, 100, 50, 50)[3] > 250, "still whole in the middle");
        // Cut to the filter's region (10% round the shape's bounds)
        assert_eq!(pixel(&soft, 100, 20, 50)[3], 0);
    }

    #[test]
    fn svg_strokes_clips_and_text_draw() {
        let rgba = draw(r##"<svg viewBox="0 0 100 100"><clipPath id="c"><rect width="50" height="100"/></clipPath><rect width="100" height="20" fill="lime" clip-path="url(#c)"/><path d="M10 50H90" stroke="#f00" stroke-width="10"/><text x="50" y="95" font-size="20" text-anchor="middle" fill="blue">Hi</text></svg>"##, 100);
        assert_eq!(pixel(&rgba, 100, 25, 10), [0, 255, 0, 255], "inside the clip");
        assert_eq!(pixel(&rgba, 100, 75, 10)[3], 0, "outside the clip");
        assert_eq!(pixel(&rgba, 100, 50, 50), [255, 0, 0, 255], "the stroke");
        assert_eq!(pixel(&rgba, 100, 50, 57)[3], 0, "no wider than its width");
        assert_eq!(pixel(&rgba, 100, 5, 50)[3], 0, "butt caps end where the line does");
        let blue = (80..96).flat_map(|y| (30..70).map(move |x| (x, y))).filter(|&(x, y)| pixel(&rgba, 100, x, y) == [0, 0, 255, 255]).count();
        assert!(blue > 20, "the text drawn: {blue} pixels");
    }

    #[test]
    fn svg_logo_is_drawn_in_many_colours() {
        let logo = include_str!("../tests/fixtures/agent-squire-logo.svg");
        let rgba = draw(logo, 128);
        // Hues (in twelve steps) of pixels that are clearly coloured and shown
        let mut hues = std::collections::HashSet::new();
        let mut shown = 0;
        for p in rgba.as_chunks::<4>().0.iter().filter(|p| p[3] > 200) {
            shown += 1;
            let [r, g, b] = [p[0], p[1], p[2]].map(f32::from);
            let (max, min) = (r.max(g).max(b), r.min(g).min(b));
            if max - min < 60.0 {
                continue;
            }
            let h = if max == r { ((g - b) / (max - min)).rem_euclid(6.0) } else if max == g { (b - r) / (max - min) + 2.0 } else { (r - g) / (max - min) + 4.0 };
            hues.insert((h * 2.0) as u32);
        }
        assert!(shown > 128 * 128 / 3, "most of it is drawn: {shown}");
        assert!(hues.len() >= 3, "red, green and blue spheres at least: {hues:?}");
        let mut counts: HashMap<[u8; 4], usize> = HashMap::new();
        for p in rgba.as_chunks::<4>().0.iter().filter(|p| p[3] > 0) {
            *counts.entry([p[0], p[1], p[2], p[3]]).or_default() += 1;
        }
        let most = counts.values().max().copied().unwrap_or(0);
        assert!(most < shown / 2, "not mostly one colour: {most} of {shown}");
    }

    #[test]
    fn svg_uses_that_multiply_stop_at_a_limit() {
        // Ten uses of ten uses of ... nine deep: a billion rects, were they all drawn
        let mut svg = String::from(r#"<svg viewBox="0 0 10 10"><defs><rect id="l0" width="10" height="10" fill="red" opacity=".5"/>"#);
        for i in 1..10 {
            svg += &format!(r#"<g id="l{i}">"#);
            for _ in 0..10 {
                svg += &format!(r##"<use href="#l{}"/>"##, i - 1);
            }
            svg += "</g>";
        }
        svg += r##"</defs><use href="#l9"/></svg>"##;
        assert_eq!(pixel(&draw(&svg, 10), 10, 5, 5), [255, 0, 0, 255]);
    }

    #[test]
    fn svg_closing_tags_that_close_nothing_cost_nothing_more() {
        // Many elements left open, then many closing tags of an element that was never opened: each
        // read by itself, not by looking through every open element
        let mut svg = String::from(r#"<svg viewBox="0 0 10 10"><rect width="10" height="10" fill="red"/>"#);
        svg += &"<g>".repeat(60_000);
        svg += &"</x>".repeat(400_000);
        assert_eq!(pixel(&draw(&svg, 10), 10, 5, 5), [255, 0, 0, 255]);
        // And a closing tag still closes its element and those left open inside it
        let nested = r#"<svg viewBox="0 0 10 10"><g fill="red"><g fill="blue"><g></g></x></g></g><rect width="10" height="10"/></svg>"#;
        assert_eq!(pixel(&draw(nested, 10), 10, 5, 5), [0, 0, 0, 255], "the rect is outside both groups");
        let unclosed = r#"<svg viewBox="0 0 10 10"><g fill="red"><g fill="blue"><a></g><rect width="10" height="10"/></g></svg>"#;
        assert_eq!(pixel(&draw(unclosed, 10), 10, 5, 5), [255, 0, 0, 255], "closing the inner group closed the a in it");
    }

    #[test]
    fn svg_ampersands_that_start_no_entity_are_read_in_one_pass() {
        let svg = format!(r#"<svg viewBox="0 0 10 10"><title>{}</title><rect width="10" height="10" fill="red"/></svg>"#, "&".repeat(3_000_000));
        assert_eq!(pixel(&draw(&svg, 10), 10, 5, 5), [255, 0, 0, 255]);
        assert_eq!(decode_entities("a &amp; b &#65;&#x42; &nope; &lt"), "a & b AB &nope; &lt");
        assert_eq!(decode_entities("&averyveryverylongname;&amp;"), "&averyveryverylongname;&", "an entity is short");
    }

    #[test]
    fn svg_a_rule_for_many_selectors_keeps_one_copy_of_its_declarations() {
        // 200,000 selectors sharing 200 KB of declarations: 40 GB, were each given its own copy
        let decls = "fill:red;".to_string() + &"stroke-dasharray:1 2 3 4 5 6 7 8;".repeat(6000);
        let svg = format!(r#"<svg viewBox="0 0 10 10"><style>{}rect{{{decls}}}</style><rect width="10" height="10"/></svg>"#, "a,".repeat(200_000));
        assert_eq!(pixel(&draw(&svg, 10), 10, 5, 5), [255, 0, 0, 255]);
    }

    #[test]
    fn svg_style_rules_stop_at_a_limit() {
        // 5,000 rules for each of 4,000 elements: the first are styled, and past the limit the rest
        // are drawn as their attributes say
        let mut svg = String::from(r#"<svg viewBox="0 0 20 10"><style>"#);
        svg += &".c{fill:red}".repeat(5000);
        svg += r#"</style><rect class="c" width="10" height="10"/>"#;
        svg += &r#"<g class="c"/>"#.repeat(4000);
        svg += r#"<rect class="c" x="10" width="10" height="10"/></svg>"#;
        let rgba = rasterize(&svg, 20, 10).unwrap().rgba;
        let at = |x: usize| [rgba[(5 * 20 + x) * 4], rgba[(5 * 20 + x) * 4 + 1], rgba[(5 * 20 + x) * 4 + 2], rgba[(5 * 20 + x) * 4 + 3]];
        assert_eq!(at(5), [255, 0, 0, 255], "styled by the rules");
        assert_eq!(at(15), [0, 0, 0, 255], "past the limit: black, as a rect with no fill is");
    }

    #[test]
    fn svg_a_paint_of_many_urls_is_one_url_and_what_follows_it() {
        // (Read one inside the next, 200,000 deep, this overflowed the stack)
        let svg = format!(r#"<svg viewBox="0 0 10 10"><rect width="10" height="10" fill="{}"/></svg>"#, "url(#a)".repeat(200_000));
        assert_eq!(pixel(&draw(&svg, 10), 10, 5, 5)[3], 0, "no such gradient, and no colour after it: nothing");
        assert_eq!(parse_paint("url(#a) red"), Some(Paint::Url("a".into(), Box::new(Paint::Color([1.0, 0.0, 0.0, 1.0])))));
        assert_eq!(parse_paint("url('#a') currentColor"), Some(Paint::Url("a".into(), Box::new(Paint::Current))));
        assert_eq!(parse_paint("url(#a)"), Some(Paint::Url("a".into(), Box::new(Paint::None))));
    }

    /// The spaces between words are kept, one for any run of them (2026-12-22: every space in a
    /// `<text>` was dropped, "Blue Cherub" drawn "BlueCherub").
    #[test]
    fn svg_words_keep_the_spaces_between_them() {
        // Where the ink of `text` starts and ends across, 400 pixels wide
        let ink = |attrs: &str, text: &str| {
            let rgba = draw(&format!(r##"<svg viewBox="0 0 400 400"><text x="200" y="200" font-size="40" fill="#f00" {attrs}>{text}</text></svg>"##), 400);
            let xs: Vec<u32> = (0..400).filter(|x| (0..400).any(|y| pixel(&rgba, 400, *x, y)[3] > 0)).collect();
            (xs[0], xs[xs.len() - 1])
        };
        let (from, to) = ink("", "ab");
        let spaced = ink("", "a b");
        assert!(spaced.0 == from && spaced.1 >= to + 8, "a space between: {spaced:?} against {:?}", (from, to));
        // One however many are written and wherever they are, none at the start or the end
        for same in ["  a \n  b  ", "a<tspan> b</tspan>", "a <tspan>b</tspan>", "a <tspan> b </tspan> "] {
            for anchor in ["start", "middle", "end"] {
                let attrs = format!(r#"text-anchor="{anchor}""#);
                assert_eq!(ink(&attrs, same), ink(&attrs, "a b"), "{same:?} {anchor}");
            }
        }
    }

    /// Text at `font-weight` bold is thicker, and italic leans, however either is given; a
    /// `tspan` can put it back (2026-12-22: every weight was drawn regular).
    #[test]
    fn svg_text_is_bold_and_italic_as_it_says() {
        let drawn = |attrs: &str, text: &str| draw(&format!(r#"<svg viewBox="0 0 200 200"><text x="20" y="150" font-size="100" {attrs}>{text}</text></svg>"#), 200);
        let ink = |rgba: &[u8]| rgba.as_chunks::<4>().0.iter().map(|p| u64::from(p[3])).sum::<u64>();
        let plain = drawn("", "Hl");
        for bold in [r#"font-weight="700""#, r#"font-weight="bold""#, r#"style="font-weight: 600""#] {
            assert!(ink(&drawn(bold, "Hl")) > ink(&plain) * 11 / 10, "{bold}");
        }
        assert_eq!(drawn(r#"font-weight="500""#, "Hl"), plain);
        assert_eq!(drawn(r#"font-weight="bold""#, r#"<tspan font-weight="normal">Hl</tspan>"#), plain);
        // (An l's top is right of its foot)
        let across = |rgba: &[u8], y: u32| (0..200).find(|x| pixel(rgba, 200, *x, y)[3] > 128).unwrap();
        let (upright, leaning) = (drawn("", "l"), drawn(r#"font-style="italic""#, "l"));
        assert_eq!(across(&upright, 80), across(&upright, 145));
        assert!(across(&leaning, 80) > across(&leaning, 145) + 5);
    }

    #[test]
    fn svg_tspans_nested_without_end_stop_at_a_depth() {
        // (Each walked inside the one round it, 50,000 deep, this overflowed the stack)
        let svg = format!(r#"<svg viewBox="0 0 40 20"><text y="15" font-size="16" fill="red">{}deep{}Hi</text></svg>"#, "<tspan>".repeat(50_000), "</tspan>".repeat(50_000));
        let rgba = rasterize(&svg, 40, 20).unwrap().rgba;
        assert!(rgba.as_chunks::<4>().0.contains(&[255, 0, 0, 255]), "the text outside the tspans is still drawn");
    }

    #[test]
    fn svg_an_offset_past_any_pixel_moves_everything_away() {
        for d in ["-1e30", "1e30", "-inf", "inf", "NaN"] {
            let svg = format!(r#"<svg viewBox="0 0 10 10"><filter id="f" x="-10" y="-10" width="30" height="30"><feOffset dx="{d}" dy="{d}"/></filter><rect width="10" height="10" fill="red" filter="url(#f)"/></svg>"#);
            let p = pixel(&draw(&svg, 10), 10, 5, 5);
            // (A move that isn't a number, as one without end times no scale is, moves nothing)
            assert!(p[3] == 0 || !d.contains("e30"), "{d}: moved off the picture, {p:?}");
        }
    }

    #[test]
    fn svg_elements_long_to_read_stop_being_drawn_at_a_limit() {
        // An element with a megabyte of attributes, used 400 times: each use reads it again, so
        // past the limit nothing more is drawn (the blue square over the red one, here)
        let mut svg = format!(r#"<svg viewBox="0 0 10 10"><defs><rect id="r" width="10" height="10" fill="red" data-long="{}"/></defs>"#, "x".repeat(1 << 20));
        svg += &r##"<use href="#r"/>"##.repeat(400);
        svg += r#"<rect width="10" height="10" fill="blue"/></svg>"#;
        assert_eq!(pixel(&draw(&svg, 10), 10, 5, 5), [255, 0, 0, 255]);
        // Used a few times, what follows is drawn
        let few = svg.replacen(&r##"<use href="#r"/>"##.repeat(400), &r##"<use href="#r"/>"##.repeat(4), 1);
        assert_eq!(pixel(&draw(&few, 10), 10, 5, 5), [0, 0, 255, 255]);
    }

    #[test]
    fn svg_shapes_painted_over_each_other_stop_at_a_limit() {
        // 3,000 squares each covering the whole picture, then a blue one: more paint than the
        // picture is given, so the last isn't drawn
        let mut svg = String::from(r#"<svg viewBox="0 0 8 8">"#);
        svg += &r#"<rect width="8" height="8" fill="red"/>"#.repeat(3000);
        svg += r#"<rect width="8" height="8" fill="blue"/></svg>"#;
        assert_eq!(pixel(&draw(&svg, 8), 8, 4, 4), [255, 0, 0, 255]);
        let few = svg.replacen(&r#"<rect width="8" height="8" fill="red"/>"#.repeat(3000), &r#"<rect width="8" height="8" fill="red"/>"#.repeat(30), 1);
        assert_eq!(pixel(&draw(&few, 8), 8, 4, 4), [0, 0, 255, 255]);
    }

    #[test]
    fn svg_merge_nodes_count_as_filter_steps() {
        // A merge of more nodes than a picture has layers for: drawn without its filter
        let svg = |nodes: usize| format!(r#"<svg viewBox="0 0 10 10"><filter id="f"><feFlood flood-color="blue" result="b"/><feMerge>{}</feMerge></filter><rect width="10" height="10" fill="red" filter="url(#f)"/></svg>"#, r#"<feMergeNode in="b"/>"#.repeat(nodes));
        assert_eq!(pixel(&draw(&svg(3), 10), 10, 5, 5), [0, 0, 255, 255], "a few merged: the flood");
        assert_eq!(pixel(&draw(&svg(MAX_LAYERS + 1), 10), 10, 5, 5), [255, 0, 0, 255], "too many: the shape as it is");
    }

    #[test]
    fn svg_layers_alive_at_once_fit_memory_whatever_the_pictures_size() {
        for side in [1usize, 64, 512, 1024, MAX_SIDE as usize] {
            let most = most_alive(side, side);
            assert!(most * side * side * std::mem::size_of::<[f32; 4]>() <= MAX_LAYER_BYTES, "{side}: {most} canvases");
            assert!(most > FILTER_SPARE + 2, "{side}: room for a filter in a group");
        }
    }

    #[test]
    fn svg_without_a_size_is_refused() {
        assert_eq!(rasterize("<html></html>", 10, 10), Err(SvgError::NotSvg));
        assert_eq!(rasterize(r#"<svg viewBox="0 0 0 10"/>"#, 10, 10), Err(SvgError::BadSize));
        assert_eq!(rasterize(r#"<svg viewBox="0 0 10 10"/>"#, 0, 10), Err(SvgError::BadSize));
        assert_eq!(size(r#"<svg width="20px" height="10"/>"#), Ok((20.0, 10.0)));
    }
}
