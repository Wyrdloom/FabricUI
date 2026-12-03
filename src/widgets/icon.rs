//! Icons drawn from SVG path data, so Web UI's icons (`.webui` files: lines of path data,
//! stroked round) are drawn as they are. Each is rasterized once per pixel size into the glyph
//! atlas and drawn tinted, as text is.

use crate::access::Role;
use crate::context::{Context, CursorIcon, Id};
use crate::geom::{Color, Rect, Vec2, vec2};
use crate::paint::{Quad, TextureId, kind};
use crate::path::{PathError, Seg, clip_polygon, flatten, parse, stroke};
use crate::ui::{Response, Sense, Ui};
use fabric_font::{Outline, Segment, rasterize};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};

/// Web UI's icons are drawn in this box, stroked this wide.
const WEBUI_VIEWBOX: [f32; 4] = [-100.0, -100.0, 200.0, 200.0];
const WEBUI_STROKE: f32 = 10.0;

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
    /// Stroked this wide (in the view box's units), round.
    stroke: Option<f32>,
}

/// An icon from SVG path data in a view box, drawn in one colour (`Ui::icon`). Paths are
/// filled, stroked (round joins and caps), or both, as SVG draws them.
#[derive(Clone, Debug, PartialEq)]
pub struct Icon {
    viewbox: [f32; 4],
    paths: Vec<IconPath>,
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
            Ok(IconPath { d: d.to_string(), segs, fill: true, stroke: None })
        }).collect::<Result<Vec<_>, IconError>>()?;
        Ok(Icon { viewbox, paths, key: 0 }.keyed())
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
            let width = parts.iter().filter_map(|p| p.trim().parse::<f32>().ok().filter(|w| w.is_finite())).next_back().unwrap_or(WEBUI_STROKE);
            let width = width.min(widest_stroke(WEBUI_VIEWBOX));
            let segs = parse(d).map_err(|error| IconError::BadPath { path: paths.len(), error })?;
            paths.push(IconPath { d: d.to_string(), segs, fill: false, stroke: Some(width) });
        }
        Ok(Icon { viewbox: WEBUI_VIEWBOX, paths, key: 0 }.keyed())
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
            (&p.d, p.fill, p.stroke.map(f32::to_bits)).hash(&mut h);
        }
        self.key = h.finish();
        self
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
        let map = |p: Vec2| vec2((p.x - vx) * s + ox, px as f32 - ((p.y - vy) * s + oy));
        let tolerance = 0.2;
        // Everything is cut to the icon's square and a pixel round it, so however far a path
        // reaches, what's rasterized is no larger than the icon
        let square = [-1.0, -1.0, px as f32 + 1.0, px as f32 + 1.0];
        let draw = |polys: &[Vec<Vec2>], out: &mut [u8], work: &mut Work| -> Option<()> {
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
            let m = rasterize(&o, 1.0, 0.0);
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
                    draw(&lines.iter().map(|l| l.points.clone()).collect::<Vec<_>>(), &mut out, &mut work)?;
                }
                if let Some(w) = p.stroke {
                    let made = stroke(&lines, w * s, tolerance, &mut stroke_points)?;
                    work.stroke_points += made.iter().map(Vec::len).sum::<usize>();
                    strokes.extend(made);
                }
            }
            // (Every stroke at once: its pieces all turn the same way, so they add up)
            draw(&strokes, &mut out, &mut work)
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
        let px = (rect.width().min(rect.height()) * ppp).round().clamp(1.0, 512.0) as u32;
        let Some(at) = self.ctx.icon_in_atlas(icon, px) else { return };
        let side = px as f32 / ppp;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::Harness;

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
            let mut fonts = crate::text::Fonts::new();
            fonts.set_system_fonts(false);
            h.ctx().fonts = fonts;
            h.steps(3);
            assert!(glyphs_drawn(&mut h) == want, "round {round}: drawn from the old atlas's places");
        }
    }
}
