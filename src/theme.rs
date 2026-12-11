//! Colours, sizes and spacing for every widget.

use crate::geom::{Color, Vec2, vec2};
use crate::look::{Glows, HeadingStyle, Mark, SegmentLook, Texture};
use crate::text::FontId;

/// The font code is drawn in by default: the bundled monospaced font, when there is one.
#[cfg(feature = "mono-font")]
const CODE_FONT: FontId = FontId::MONO;
#[cfg(not(feature = "mono-font"))]
const CODE_FONT: FontId = FontId::DEFAULT;

/// How a widget looks in one state (idle, hovered, active).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct WidgetVisuals {
    pub bg: Color,
    pub text: Color,
    pub border: Color,
}

/// Look of a button-like widget across its states.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ButtonStyle {
    pub idle: WidgetVisuals,
    pub hovered: WidgetVisuals,
    pub active: WidgetVisuals,
    pub disabled: WidgetVisuals,
}

impl ButtonStyle {
    /// A button style built from one base colour (darker idle, lighter hovered).
    pub fn from_color(base: Color, text: Color) -> ButtonStyle {
        let w = |c: Color| WidgetVisuals { bg: c, text, border: Color::TRANSPARENT };
        ButtonStyle {
            idle: w(base),
            hovered: w(base.lerp(Color::WHITE, 0.12)),
            active: w(base.lerp(Color::BLACK, 0.2)),
            disabled: WidgetVisuals { bg: base.lerp(Color::BLACK, 0.45), text: text.alpha(0.45), border: Color::TRANSPARENT },
        }
    }
}

/// What a message is about: its colours in the theme (`Theme::variant`), for alerts by a
/// button (`Ui::action_note`) and toasts.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum Variant {
    #[default]
    Info,
    Success,
    Warning,
    Error,
}

/// Colours, sizes and spacing for every widget, and the theme's character: its heading font and
/// style, a mark beside headings, how groups and panels are framed and a texture behind them.
/// `Theme::dark()` is the default; `Theme::from_palette` makes one from a few colours, and the
/// `themes` feature has Task Proxy's 48 (`Theme::named`, `themes::ALL`).
#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    pub panel_bg: Color,
    pub group_bg: Color,
    pub header_bg: Color,
    pub text: Color,
    pub weak_text: Color,
    pub strong_text: Color,
    pub accent: Color,
    /// Links' text (readable as text on panels and groups, as the accent needn't be).
    pub link: Color,
    /// The box behind inline code in rich text, and the font it's in, which terminals and code
    /// editors draw in too: the bundled Noto Sans Mono (`FontId::MONO`) with the `mono-font`
    /// feature, else the default font until the app gives a monospaced font it adds.
    pub code_bg: Color,
    pub code_font: FontId,
    pub separator: Color,
    pub field_bg: Color,
    pub field_bg_hovered: Color,
    pub field_border_focused: Color,
    pub selection: Color,
    /// Behind text a search found (`RichSpan::found`, `MarkdownStyle::found`): a warm yellow tint, as browsers' find
    /// marks what it found, translucent, its text still readable on it.
    pub found: Color,
    pub scrollbar: Color,
    pub scrollbar_hovered: Color,
    pub tooltip_bg: Color,
    pub popup_bg: Color,

    pub button: ButtonStyle,
    /// Buttons that are switched on (selected tabs, toggles, segments).
    pub button_on: ButtonStyle,
    pub danger: ButtonStyle,
    /// Tabs not shown, and the one shown (Web UI's tabs: the tabs' colour, the shown one in the
    /// active colour).
    pub tab: ButtonStyle,
    pub tab_on: ButtonStyle,

    pub text_size: f32,
    pub small_text_size: f32,
    pub heading_size: f32,
    pub radius: f32,
    /// Space between consecutive widgets.
    pub item_spacing: Vec2,
    /// Inner padding of buttons and fields.
    pub button_padding: Vec2,
    /// Inner padding of groups and panels.
    pub group_padding: f32,
    /// Height of buttons, fields and sliders.
    pub row_height: f32,
    pub indent: f32,
    pub scrollbar_width: f32,
    /// Seconds the pointer rests on a widget before its tooltip shows.
    pub tooltip_delay: f64,
    /// Seconds the pointer rests on a menu's item before its submenu opens (or another's
    /// closes, while the pointer heads for that submenu).
    pub submenu_delay: f64,
    /// The ring round the widget with keyboard focus, and how wide it is.
    pub focus_ring: Color,
    pub focus_ring_width: f32,
    /// Nothing blinks or animates (the caret stays on).
    pub reduce_motion: bool,
    /// Links are underlined, not only coloured.
    pub underline_links: bool,

    /// The heading font's families, first choice first, as a CSS font stack (`"Palatino
    /// Linotype", Georgia, serif`): the context loads the first it finds (`Fonts::load_family`)
    /// into `heading_font` when the theme is first used, and again when fonts are added or the
    /// system's are turned on or off (unless the app set `heading_font`). Empty: the default font.
    pub heading_family: &'static [&'static str],
    /// The font headings and panel titles are drawn in (None: the default font). Set by the
    /// context from `heading_family`, or by the app.
    pub heading_font: Option<FontId>,
    /// Headings are drawn in capitals (the screen reader still reads them as written).
    pub heading_caps: bool,
    /// Room added after each letter of headings and panel titles, in ems of their size, as CSS's
    /// `letter-spacing` (Task Proxy's themes space out headings drawn in capitals by 0.06).
    pub heading_spacing: f32,
    pub heading_style: HeadingStyle,
    /// The colours headings are drawn in, by their style (readable on the panel and group
    /// backgrounds).
    pub heading_colors: [Color; 2],
    /// A small picture before each heading, in `mark_colors`.
    pub mark: Option<Mark>,
    pub mark_colors: [Color; 3],
    /// A pattern behind panels (`Ui::paint_background`), in `texture_color` (faint: its alpha
    /// is its strength).
    pub texture: Option<Texture>,
    pub texture_color: Color,
    /// The colours of a texture drawn in several (`Texture::Confetti`): each piece in one of
    /// them, at their alpha (faint, as `texture_color`). None: all in `texture_color`.
    pub texture_colors: Option<[Color; 4]>,
    /// Soft lights behind the page (`Ui::paint_background`): from beyond its top right corner in
    /// the first of `glow_colors`, from beyond its bottom left in the second, each fading out (their
    /// alpha is their strength).
    pub glows: Glows,
    pub glow_colors: [Color; 2],
    /// How groups and panels are framed.
    pub segment: SegmentLook,
    /// Groups and panels filled with a gradient from the first colour at their top left to the
    /// second at their bottom right (the angled look's), in place of `group_bg`, which is their
    /// mix. None: filled with `group_bg`.
    pub group_gradient: Option<[Color; 2]>,
    /// Terminals' default colours, cursor and selection.
    pub terminal: crate::widgets::TerminalTheme,
    /// Code editors' colours: text, gutter, selection, diagnostics, and the highlighting palette.
    pub code: crate::widgets::CodeTheme,
    /// Messages' looks (`bg`, `text`, and `border` for the stripe down their side), by variant.
    pub info: WidgetVisuals,
    pub success: WidgetVisuals,
    pub warning: WidgetVisuals,
    pub error: WidgetVisuals,
    /// A count's pill on a button or tab.
    pub badge: WidgetVisuals,
    /// Drawn over the window behind a modal dialog.
    pub modal_backdrop: Color,
    /// The palette it was made from (`from_palette`), for drawing in its colours by name
    /// (`named_color`).
    pub palette: Option<Palette>,
}

/// The colours a theme is made from: Task Proxy's seven (and Web UI's).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Palette {
    pub dark: bool,
    /// The page.
    pub background: Color,
    /// The title bar; headers are the background mixed with it.
    pub title: Color,
    /// The main accent: switched-on buttons, focus, selection.
    pub primary: Color,
    pub secondary: Color,
    pub tertiary: Color,
    /// What's current (the page open).
    pub active: Color,
    /// Buttons.
    pub button: Color,
}

impl Palette {
    /// A palette from seven colours written `#rrggbb` (as Task Proxy's table has them):
    /// background, title, primary, secondary, tertiary, active and button.
    pub fn from_hex(dark: bool, colors: [u32; 7]) -> Palette {
        let c = colors.map(hex);
        Palette { dark, background: c[0], title: c[1], primary: c[2], secondary: c[3], tertiary: c[4], active: c[5], button: c[6] }
    }
}

/// A theme's character besides its colours, for `Theme::from_palette`.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct Look {
    pub heading_family: &'static [&'static str],
    pub heading_caps: bool,
    pub heading_style: HeadingStyle,
    pub mark: Option<Mark>,
    pub texture: Option<Texture>,
    pub segment: SegmentLook,
    /// Soft lights behind the page.
    pub glows: Glows,
}

/// A colour written `0xrrggbb`.
pub const fn hex(rgb: u32) -> Color {
    Color::rgb(((rgb >> 16) & 0xff) as f32 / 255.0, ((rgb >> 8) & 0xff) as f32 / 255.0, (rgb & 0xff) as f32 / 255.0)
}

/// WCAG's relative luminance of an opaque colour.
pub fn luminance(c: Color) -> f32 {
    let ch = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    0.2126 * ch(c.0[0]) + 0.7152 * ch(c.0[1]) + 0.0722 * ch(c.0[2])
}

/// WCAG's contrast ratio between two opaque colours: 4.5 is enough for text, 3 for anything
/// else that must be seen (an outline, a ring).
pub fn contrast(a: Color, b: Color) -> f32 {
    let (x, y) = (luminance(a), luminance(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// `c`, moved toward white or black only as far as it needs to reach `ratio` against every one
/// of `backgrounds`: whichever way gets there with the smaller change. Kept as it is when it
/// already does. When neither way can, the colour on either way that reads best against the
/// background it reads worst on.
pub fn readable(c: Color, backgrounds: &[Color], ratio: f32) -> Color {
    let worst = |c: Color| backgrounds.iter().map(|b| contrast(c, *b)).fold(f32::MAX, f32::min);
    let opaque = |v: Color| Color(v.0.map(|v| v.clamp(0.0, 1.0))).alpha(c.0[3]);
    let distance = |v: Color| (0..3).map(|i| (v.0[i] - c.0[i]).powi(2)).sum::<f32>();
    // The first colour that reaches it each way, and the best seen on the way
    let mut found: Option<Color> = None;
    let mut best = (worst(c), c);
    for toward in [Color::WHITE, Color::BLACK] {
        for step in 0..=40 {
            let moved = opaque(c.lerp(toward, step as f32 / 40.0));
            let w = worst(moved);
            if w >= ratio {
                if found.is_none_or(|f| distance(moved) < distance(f)) {
                    found = Some(moved);
                }
                break;
            }
            if w > best.0 {
                best = (w, moved);
            }
        }
    }
    found.unwrap_or(best.1)
}

/// How opaque a highlighted heading's mark is, laid over the panel under the heading's text.
pub(crate) const HIGHLIGHT_ALPHA: f32 = 0.45;

/// A highlighted heading's mark from `c`: moved away from the heading's `text` colour only as
/// far as `text` must be to read at 4.5:1 on the mark laid over each of `panels` (2026-12-03:
/// about 3.2:1 on a bright accent over `#333333`).
fn highlight_mark(c: Color, text: Color, panels: &[Color]) -> Color {
    let away = if luminance(text) > 0.5 { Color::BLACK } else { Color::WHITE };
    let opaque = |v: Color| Color(v.0.map(|v| v.clamp(0.0, 1.0))).alpha(1.0);
    let reads = |m: Color| panels.iter().all(|p| contrast(text, over(*p, m, HIGHLIGHT_ALPHA)) >= 4.5);
    (0..=40).map(|step| opaque(c.lerp(away, step as f32 / 40.0))).find(|m| reads(*m)).unwrap_or(away)
}

/// What a search found is marked with on dark panels, and on light ones.
pub(crate) const FOUND_DARK: Color = Color::rgba(0.95, 0.74, 0.16, 0.42);
pub(crate) const FOUND_LIGHT: Color = Color::rgba(1.0, 0.84, 0.18, 0.6);

/// `tint` as translucent as it must be for every one of `texts` to read at 4.5:1 on it laid over each of `panels`
/// (as it was when they already do), never fainter than a fifth of its strength.
pub(crate) fn found_tint(tint: Color, texts: &[Color], panels: &[Color]) -> Color {
    let reads = |a: f32| texts.iter().all(|t| panels.iter().all(|p| contrast(*t, over(*p, tint, a)) >= 4.5));
    let full = tint.0[3];
    (0..=16).map(|step| full * (1.0 - step as f32 / 20.0)).find(|a| reads(*a)).map_or(tint.alpha(full * 0.2), |a| tint.alpha(a))
}

/// Colour `top` laid over `bottom` at `amount` (0 to 1), as CSS's `color-mix(top amount%,
/// transparent)` over an opaque background.
fn over(bottom: Color, top: Color, amount: f32) -> Color {
    bottom.lerp(Color(top.0.map(|v| v.clamp(0.0, 1.0))).alpha(1.0), amount).alpha(1.0)
}

/// The text colour for a background: white or near black, whichever reads better.
fn text_on(bg: Color) -> Color {
    let black = hex(0x101010);
    if contrast(Color::WHITE, bg) >= contrast(black, bg) { Color::WHITE } else { black }
}

/// A button style from `base` with readable text on every state: the base moved away from the
/// text colour until its idle, hovered and pressed looks all read at 4.5:1.
/// A button on `bg` in `text` (moved until it reads), with a `border`: lighter when hovered,
/// darker when pressed, as `ButtonStyle::from_color`.
fn raised_button(bg: Color, text: Color, border: Color) -> ButtonStyle {
    let mut style = ButtonStyle::from_color(bg, text);
    for v in [&mut style.idle, &mut style.hovered, &mut style.active] {
        v.text = readable(text, &[v.bg], 4.5);
        v.border = border;
    }
    style
}

fn readable_button(base: Color) -> ButtonStyle {
    let text = text_on(base);
    let away = if text == Color::WHITE { Color::BLACK } else { Color::WHITE };
    for step in 0..=20 {
        let style = ButtonStyle::from_color(base.lerp(away, step as f32 / 20.0), text);
        if [style.idle, style.hovered, style.active].iter().all(|v| contrast(v.text, v.bg) >= 4.5) {
            return style;
        }
    }
    ButtonStyle::from_color(away, text)
}

/// Accessibility choices an app offers (Task Proxy's Accessibility tab), applied to a theme by
/// `Theme::with_accessibility`.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Accessibility {
    /// Text and everything sized with it, as a share of the usual: Task Proxy offers 0.8 to 1.6.
    pub text_scale: f32,
    /// Nothing blinks or animates.
    pub reduce_motion: bool,
    /// Links are underlined, not only coloured.
    pub underline_links: bool,
    /// A thicker focus ring in a colour that stands out more.
    pub strong_focus: bool,
    /// Tooltips show when the pointer rests on a widget.
    pub tooltips: bool,
}

impl Default for Accessibility {
    /// Task Proxy's defaults: text at its usual size, tooltips on, and nothing else changed
    /// from the theme.
    fn default() -> Self {
        Accessibility { text_scale: 1.0, reduce_motion: false, underline_links: false, strong_focus: false, tooltips: true }
    }
}

impl Accessibility {
    /// The smallest and largest text scales Task Proxy offers.
    pub const MIN_TEXT_SCALE: f32 = 0.8;
    pub const MAX_TEXT_SCALE: f32 = 1.6;
}

impl Theme {
    /// A dark theme close to the Fabric Creator's panel.
    pub fn dark() -> Theme {
        let text = Color::rgb(0.90, 0.90, 0.93);
        let accent = Color::rgb(0.30, 0.52, 0.90);
        Theme {
            panel_bg: Color::rgb(0.105, 0.105, 0.125),
            group_bg: Color::rgb(0.14, 0.14, 0.165),
            header_bg: Color::rgb(0.18, 0.18, 0.215),
            text,
            weak_text: Color::rgb(0.62, 0.62, 0.68),
            strong_text: Color::WHITE,
            accent,
            link: Color::rgb(0.40, 0.60, 0.95),
            code_bg: Color::rgb(0.19, 0.19, 0.23),
            code_font: CODE_FONT,
            separator: Color::rgb(0.25, 0.25, 0.29),
            field_bg: Color::rgb(0.075, 0.075, 0.09),
            field_bg_hovered: Color::rgb(0.095, 0.095, 0.115),
            field_border_focused: accent,
            selection: accent.alpha(0.45),
            found: FOUND_DARK,
            scrollbar: Color::rgba(1.0, 1.0, 1.0, 0.16),
            scrollbar_hovered: Color::rgba(1.0, 1.0, 1.0, 0.3),
            tooltip_bg: Color::rgb(0.06, 0.06, 0.075),
            popup_bg: Color::rgb(0.12, 0.12, 0.145),
            button: ButtonStyle::from_color(Color::rgb(0.21, 0.21, 0.25), text),
            button_on: ButtonStyle::from_color(Color::rgb(0.22, 0.36, 0.62), Color::WHITE),
            danger: ButtonStyle::from_color(Color::rgb(0.55, 0.16, 0.16), Color::WHITE),
            tab: ButtonStyle::from_color(Color::rgb(0.18, 0.18, 0.215), text),
            tab_on: ButtonStyle::from_color(Color::rgb(0.22, 0.36, 0.62), Color::WHITE),
            text_size: 14.0,
            small_text_size: 12.0,
            heading_size: 17.0,
            radius: 4.0,
            item_spacing: vec2(6.0, 5.0),
            button_padding: vec2(8.0, 4.0),
            group_padding: 8.0,
            row_height: 24.0,
            indent: 16.0,
            scrollbar_width: 8.0,
            tooltip_delay: 0.5,
            submenu_delay: 0.2,
            focus_ring: Color::rgb(0.55, 0.72, 1.0),
            focus_ring_width: 2.0,
            reduce_motion: false,
            underline_links: true,
            heading_family: &[],
            heading_font: None,
            heading_caps: false,
            heading_spacing: 0.0,
            heading_style: HeadingStyle::Plain,
            heading_colors: [Color::WHITE, Color::WHITE],
            mark: None,
            mark_colors: [accent, accent, accent],
            texture: None,
            texture_color: Color::WHITE.alpha(0.045),
            texture_colors: None,
            glows: Glows::None,
            glow_colors: [accent.alpha(0.18), accent.alpha(0.13)],
            segment: SegmentLook::Plain,
            group_gradient: None,
            terminal: crate::widgets::TerminalTheme::dark(),
            code: crate::widgets::CodeTheme::dark(),
            info: WidgetVisuals { bg: Color::rgb(0.10, 0.17, 0.29), text: Color::rgb(0.86, 0.91, 1.0), border: Color::rgb(0.38, 0.6, 0.98) },
            success: WidgetVisuals { bg: Color::rgb(0.08, 0.21, 0.13), text: Color::rgb(0.84, 0.97, 0.88), border: Color::rgb(0.3, 0.75, 0.45) },
            warning: WidgetVisuals { bg: Color::rgb(0.25, 0.19, 0.05), text: Color::rgb(1.0, 0.93, 0.78), border: Color::rgb(0.93, 0.7, 0.2) },
            error: WidgetVisuals { bg: Color::rgb(0.29, 0.09, 0.09), text: Color::rgb(1.0, 0.86, 0.86), border: Color::rgb(0.92, 0.36, 0.36) },
            badge: WidgetVisuals { bg: Color::rgb(0.75, 0.16, 0.16), text: Color::WHITE, border: Color::rgb(0.105, 0.105, 0.125) },
            modal_backdrop: Color::rgba(0.0, 0.0, 0.0, 0.5),
            palette: None,
        }
    }

    /// A theme made from a palette and a look, as Task Proxy's are: every colour worked out from
    /// the palette's, and moved toward white or black where it must to stay readable (text at
    /// 4.5:1 on every background it's drawn on, focus at 3:1). Sizes are the dark theme's.
    pub fn from_palette(p: &Palette, look: &Look) -> Theme {
        let bg = p.background;
        let near_black = hex(0x1a1a1a);
        // The ink headings and outlines are drawn with: white on dark themes, the title colour
        // on light ones when it reads as text
        let ink = if p.dark { Color::WHITE } else if contrast(p.title, bg) >= 4.5 { p.title } else { near_black };
        // Heading accents: the palette's colours that stand out on the background, as Task
        // Proxy picks them
        let standing: Vec<Color> = [p.primary, p.tertiary, p.button, p.active, p.title].into_iter().filter(|c| contrast(*c, bg) >= 3.0).collect();
        let a = standing.first().copied().unwrap_or(if p.dark { Color::WHITE } else { near_black });
        let b = standing.iter().copied().find(|c| *c != a).unwrap_or(a);
        let c = standing.iter().copied().find(|c| *c != a && *c != b).unwrap_or(p.secondary);
        let group_bg = segment_fill(look.segment, bg, ink, a, b, p.dark);
        // The angled look's gradient, as Task Proxy draws it (`linear-gradient(135deg, a 14%, b 6%)` over the page):
        // its ends are read on as the groups are
        let group_gradient = (look.segment == SegmentLook::Angled).then(|| [over(bg, a, 0.14), over(bg, b, 0.06)]);
        let group_bg = group_gradient.map_or(group_bg, |[from, to]| from.lerp(to, 0.5));
        let header_bg = over(bg, p.title, 0.2);
        // Fields stand out from the group they're in: darker on dark themes, lighter on light
        // ones, or tinted with the ink where groups are nearly white already
        let field_bg = if p.dark { over(bg, Color::BLACK, 0.3) } else { over(bg, Color::WHITE, 0.7) };
        let field_bg = if contrast(field_bg, group_bg) < 1.08 { over(group_bg, ink, 0.06) } else { field_bg };
        let tooltip_bg = if p.dark { over(bg, Color::BLACK, 0.45) } else { over(bg, Color::WHITE, 0.85) };
        let popup_bg = over(bg, ink, 0.06);
        let code_bg = over(group_bg, ink, 0.1);
        let ends = group_gradient.unwrap_or([group_bg; 2]);
        let backgrounds = [bg, group_bg, header_bg, field_bg, popup_bg, tooltip_bg, code_bg, ends[0], ends[1]];
        let text = readable(if p.dark { over(bg, Color::WHITE, 0.9) } else { over(bg, near_black, 0.92) }, &backgrounds, 4.5);
        let strong_text = readable(if p.dark { Color::WHITE } else { hex(0x101010) }, &backgrounds, 4.5);
        let weak_text = readable(over(text, bg, 0.35), &backgrounds, 4.5);
        let panels = [bg, group_bg, ends[0], ends[1]];
        let accent = readable(p.primary, &panels, 3.0);
        let mut heading_colors = [readable(a, &panels, 4.5), readable(b, &panels, 4.5)];
        // A highlighted heading is the strong text on a mark of the second colour: the mark is
        // what must let it read
        if look.heading_style == HeadingStyle::Highlight {
            heading_colors[1] = highlight_mark(heading_colors[1], strong_text, &panels);
        }
        let dark = Theme::dark();
        // How strong the texture is: its colours' alpha
        let strength = if p.dark { 0.045 } else { 0.06 };
        // Code, terminals and messages light on light themes, dark on dark ones, their text kept
        // readable on them (2026-12-03: every theme's were the dark theme's)
        let (mut code, mut terminal) = if p.dark { (crate::widgets::CodeTheme::dark(), crate::widgets::TerminalTheme::dark()) } else { (crate::widgets::CodeTheme::light(), crate::widgets::TerminalTheme::light()) };
        code.text = readable(code.text, &[code.bg], 4.5);
        code.palette = code.palette.iter().map(|&c| readable(c, &[code.bg], 4.5)).collect();
        code.line_number = readable(code.line_number, &[code.gutter_bg], 4.5);
        code.line_number_active = readable(code.line_number_active, &[code.gutter_bg], 4.5);
        code.found = found_tint(code.found, &[code.text], &[code.bg]);
        // (Lines' tones, behind their numbers in the gutter and, where an app tints whole lines, behind their code:
        // only as strong as lets the numbers and the code still read on them)
        let inks = [code.line_number, code.line_number_active];
        for tone in [&mut code.line_success, &mut code.line_warning, &mut code.line_danger, &mut code.line_info] {
            *tone = found_tint(found_tint(*tone, &inks, &[code.gutter_bg]), &[code.text], &[code.bg]);
        }
        terminal.fg = readable(terminal.fg, &[terminal.bg], 4.5);
        terminal.link = readable(terminal.link, &[terminal.bg], 4.5);
        let message = |bg: Color, text: Color, border: Color| WidgetVisuals { bg, text: readable(text, &[bg], 4.5), border: readable(border, &[bg], 3.0) };
        let (info, success, warning, error) = if p.dark {
            (dark.info, dark.success, dark.warning, dark.error)
        } else {
            (
                message(Color::rgb(0.91, 0.94, 1.0), Color::rgb(0.05, 0.20, 0.45), Color::rgb(0.15, 0.40, 0.85)),
                message(Color::rgb(0.90, 0.97, 0.92), Color::rgb(0.05, 0.30, 0.12), Color::rgb(0.15, 0.55, 0.28)),
                message(Color::rgb(1.0, 0.96, 0.85), Color::rgb(0.40, 0.25, 0.0), Color::rgb(0.72, 0.48, 0.0)),
                message(Color::rgb(1.0, 0.92, 0.92), Color::rgb(0.50, 0.08, 0.08), Color::rgb(0.80, 0.20, 0.20)),
            )
        };
        Theme {
            panel_bg: bg,
            group_bg,
            header_bg,
            text,
            weak_text,
            strong_text,
            accent,
            // (Text wherever text is: popups, tooltips and headers too, 2026-12-03)
            link: readable(p.primary, &backgrounds, 4.5),
            code_bg,
            separator: over(bg, ink, 0.18),
            field_bg,
            field_bg_hovered: over(field_bg, ink, 0.04),
            field_border_focused: accent,
            selection: accent.alpha(0.4),
            found: found_tint(if p.dark { FOUND_DARK } else { FOUND_LIGHT }, &[text, strong_text], &[bg, group_bg]),
            scrollbar: ink.alpha(0.18),
            scrollbar_hovered: ink.alpha(0.32),
            tooltip_bg,
            popup_bg,
            // A plain button as Web UI draws one with no colour of its own: the surface it's on,
            // raised (2026-12-04: they were drawn in the palette's button colour, which Web UI
            // keeps for buttons that ask for it, `Theme::named_color("button")`)
            button: raised_button(over(bg, ink, 0.13), text, over(bg, ink, 0.28)),
            button_on: readable_button(p.primary),
            danger: readable_button(hex(0xb42828)),
            tab: readable_button(p.title),
            tab_on: readable_button(p.active),
            focus_ring: readable(a, &panels, 3.0),
            heading_family: look.heading_family,
            heading_font: None,
            heading_caps: look.heading_caps,
            // (Capitals spaced out, as Task Proxy's `--heading-spacing`)
            heading_spacing: if look.heading_caps { 0.06 } else { 0.0 },
            heading_style: look.heading_style,
            heading_colors,
            mark: look.mark,
            mark_colors: [a, b, c],
            texture: look.texture,
            texture_color: ink.alpha(strength),
            // (Confetti in the palette's primary, tertiary, active and button colours, as Task Proxy's)
            texture_colors: Some([p.primary, p.tertiary, p.active, p.button].map(|c| c.alpha(strength))),
            glows: look.glows,
            // (Task Proxy's: `radial-gradient` of the first accent at 18% (14% on light themes) at the top, the second
            // at 13% (11%) at the bottom)
            glow_colors: [a.alpha(if p.dark { 0.18 } else { 0.14 }), b.alpha(if p.dark { 0.13 } else { 0.11 })],
            segment: look.segment,
            group_gradient,
            terminal,
            code,
            info,
            success,
            warning,
            error,
            // (Its ring the panel it's on)
            badge: WidgetVisuals { border: bg, ..dark.badge },
            // (Dimming less over light panels, which a dark veil darkens more)
            modal_backdrop: if p.dark { dark.modal_backdrop } else { Color::rgba(0.0, 0.0, 0.0, 0.35) },
            palette: Some(*p),
            ..dark
        }
    }

    /// Whether the panels are dark (light text on them).
    pub fn is_dark(&self) -> bool {
        luminance(self.panel_bg) < 0.18
    }

    /// The theme with every size and space scaled by `factor`: text, padding, spacing, row
    /// heights, indents, radii, scroll bars and the focus ring, so a larger text size keeps
    /// widgets in proportion. A factor is kept between a tenth and a hundred, and one that isn't a number or is
    /// infinite changes nothing (sizes that aren't numbers can't be laid out).
    pub fn scaled(&self, factor: f32) -> Theme {
        let f = if factor.is_finite() { factor.clamp(0.1, 100.0) } else { 1.0 };
        Theme {
            text_size: self.text_size * f,
            small_text_size: self.small_text_size * f,
            heading_size: self.heading_size * f,
            radius: self.radius * f,
            item_spacing: self.item_spacing * f,
            button_padding: self.button_padding * f,
            group_padding: self.group_padding * f,
            row_height: self.row_height * f,
            indent: self.indent * f,
            scrollbar_width: self.scrollbar_width * f,
            focus_ring_width: self.focus_ring_width * f,
            ..self.clone()
        }
    }

    /// The theme with an app's accessibility choices applied: text scaled (`scaled`), motion
    /// reduced, links underlined, a strong focus ring (twice as wide, plus one, in white or
    /// black, whichever stands out more on the panels) and tooltips off (they never show).
    pub fn with_accessibility(&self, a: &Accessibility) -> Theme {
        let scale = a.text_scale.clamp(Accessibility::MIN_TEXT_SCALE, Accessibility::MAX_TEXT_SCALE);
        let mut t = if (scale - 1.0).abs() > 1e-4 { self.scaled(scale) } else { self.clone() };
        t.reduce_motion |= a.reduce_motion;
        t.underline_links |= a.underline_links;
        if a.strong_focus {
            t.focus_ring_width = t.focus_ring_width * 2.0 + 1.0;
            let worst = |c: Color| contrast(c, t.panel_bg).min(contrast(c, t.group_bg));
            t.focus_ring = if worst(Color::WHITE) >= worst(Color::BLACK) { Color::WHITE } else { Color::BLACK };
        }
        if !a.tooltips {
            t.tooltip_delay = f64::INFINITY;
        }
        t
    }
}

impl Theme {
    /// A colour by the name Web UI gives it (`--color-{name}`, as an icon's `theme:info` names
    /// one): the palette's (`background`, `title`, `primary`, `secondary`, `tertiary`,
    /// `active`, `button`), or a message's (`info`, `success`, `warning`, `danger` or `error`).
    /// Without a palette, its parts come from the theme's own colours. None for another name.
    pub fn named_color(&self, name: &str) -> Option<Color> {
        let p = self.palette;
        Some(match name {
            "background" => p.map_or(self.panel_bg, |p| p.background),
            "title" => p.map_or(self.header_bg, |p| p.title),
            "primary" => p.map_or(self.accent, |p| p.primary),
            "secondary" => p.map_or(self.accent, |p| p.secondary),
            "tertiary" => p.map_or(self.accent, |p| p.tertiary),
            "active" => p.map_or(self.button_on.idle.bg, |p| p.active),
            "button" => p.map_or(self.button.idle.bg, |p| p.button),
            "info" => self.info.border,
            "success" => self.success.border,
            "warning" => self.warning.border,
            "danger" | "error" => self.error.border,
            _ => return None,
        })
    }

    /// The colours of messages of `variant`.
    pub fn variant(&self, variant: Variant) -> WidgetVisuals {
        match variant {
            Variant::Info => self.info,
            Variant::Success => self.success,
            Variant::Warning => self.warning,
            Variant::Error => self.error,
        }
    }
}

/// What a group or panel is filled with in each look: the background with the look's tint over
/// it (Task Proxy draws its segments see-through over the page).
fn segment_fill(look: SegmentLook, bg: Color, ink: Color, a: Color, b: Color, dark: bool) -> Color {
    let white = Color::WHITE;
    match look {
        SegmentLook::Plain => over(bg, ink, 0.05),
        SegmentLook::Glass => over(bg, ink, 0.05),
        SegmentLook::Carved => if dark { over(bg, Color::BLACK, 0.18) } else { over(bg, white, 0.45) },
        SegmentLook::Sketch => over(bg, ink, 0.03),
        SegmentLook::Card => over(bg, white, if dark { 0.04 } else { 0.7 }),
        SegmentLook::Paper => over(bg, white, if dark { 0.05 } else { 0.65 }),
        SegmentLook::Neon => over(bg, a, 0.06),
        SegmentLook::Comic => if dark { over(bg, white, 0.05) } else { white },
        SegmentLook::Organic => over(bg, a, 0.07),
        SegmentLook::Pill => over(bg, a, 0.09),
        SegmentLook::Angled => over(over(bg, a, 0.14), b, 0.06),
        SegmentLook::Ruled => over(bg, ink, 0.04),
        SegmentLook::Dashed => over(bg, a, 0.05),
    }
}

/// How much of a page segment's fill covers the page under it (`Theme::segment_bg`).
pub const SEGMENT_OPACITY: f32 = 0.82;

impl Theme {
    /// A page segment's fill: partly see-through in a theme made from a palette, as Web UI's segments are, so the page
    /// shows through it; the groups' own colour otherwise.
    pub fn segment_bg(&self) -> Color {
        // The groups' own colour (the tint mixed over the background as Web UI's browser mixes it), mostly opaque: the
        // texture shows through faintly, and the text keeps the contrast it has on the groups (2026-12-05: the tint
        // alone, blended by the GPU, came out lighter than Web UI's and the text harder to read)
        match self.palette {
            Some(_) => self.group_bg.alpha(SEGMENT_OPACITY),
            None => self.group_bg,
        }
    }
}

impl Default for Theme {
    fn default() -> Self {
        Theme::dark()
    }
}

impl Theme {
    /// Everything wrong with how readable a theme's colours are: text and weak text on every
    /// background, button text on each state, links (the accent) and headings on the panels,
    /// and the focus ring at 3:1 there. Empty for a theme that reads well. A theme written as data
    /// (Task Proxy's theme packages) is checked with it before it's offered.
    pub fn unreadable(&self) -> Vec<String> {
        let t = self;
        let mut bad = Vec::new();
        let mut wrong: Vec<String> = Vec::new();
        let mut check = |what: &str, fg: Color, bg: Color, ratio: f32| {
            let c = contrast(fg, bg);
            if c < ratio {
                bad.push(format!("{what}: {c:.2}"));
            }
        };
        // (The angled look's groups run from one colour to another: text is read on each end)
        let ends = t.group_gradient.unwrap_or([t.group_bg; 2]);
        for bg in [t.panel_bg, t.group_bg, t.header_bg, t.field_bg, t.popup_bg, t.tooltip_bg, ends[0], ends[1]] {
            check("text", t.text, bg, 4.5);
            check("weak text", t.weak_text, bg, 4.5);
            check("strong text", t.strong_text, bg, 4.5);
        }
        // Links are text wherever text is: in popups, tooltips and headers too (2026-12-03: only
        // the panels were checked)
        for bg in [t.panel_bg, t.group_bg, t.header_bg, t.field_bg, t.popup_bg, t.tooltip_bg, t.code_bg] {
            check("link", t.link, bg, 4.5);
        }
        // Code, terminals and messages: as light or dark as the theme, their text readable
        // (2026-12-03: light themes had the dark theme's)
        let dark = t.is_dark();
        if (luminance(t.code.bg) < 0.18) != dark || (luminance(t.terminal.bg) < 0.18) != dark {
            wrong.push("code or terminal not as light as the theme".to_string());
        }
        check("code text", t.code.text, t.code.bg, 4.5);
        for (k, &c) in t.code.palette.iter().enumerate() {
            check(&format!("code class {k}"), c, t.code.bg, 4.5);
        }
        check("line numbers", t.code.line_number, t.code.gutter_bg, 4.5);
        check("terminal text", t.terminal.fg, t.terminal.bg, 4.5);
        for (v, name) in [(t.info, "info"), (t.success, "success"), (t.warning, "warning"), (t.error, "error")] {
            check(name, v.text, v.bg, 4.5);
            check(&format!("{name} stripe"), v.border, v.bg, 3.0);
            if (luminance(v.bg) < 0.18) != dark {
                wrong.push(format!("{name} not as light as the theme"));
            }
        }
        check("badge", t.badge.text, t.badge.bg, 4.5);
        if t.badge.border != t.panel_bg {
            wrong.push("badge ring not the panel".to_string());
        }
        for style in [t.button, t.button_on, t.danger, t.tab, t.tab_on] {
            for v in [style.idle, style.hovered, style.active] {
                check("button", v.text, v.bg, 4.5);
            }
        }
        for bg in [t.panel_bg, t.group_bg, ends[0], ends[1]] {
            check("inline code", t.text, t.code_bg, 4.5);
            check("accent", t.accent, bg, 3.0);
            check("focus ring", t.focus_ring, bg, 3.0);
            let heading = match t.heading_style {
                HeadingStyle::Plain | HeadingStyle::Highlight => [t.strong_text; 2],
                HeadingStyle::Gradient => t.heading_colors,
                _ => [t.heading_colors[0]; 2],
            };
            for h in heading {
                check("heading", h, bg, 4.5);
            }
            if t.heading_style == HeadingStyle::Highlight {
                check("highlighted heading", t.strong_text, over(bg, t.heading_colors[1], HIGHLIGHT_ALPHA), 4.5);
            }
        }
        // Text a search found, on its mark over the panels, and code on its mark in an editor
        for bg in [t.panel_bg, t.group_bg] {
            check("found text", t.text, over(bg, t.found, t.found.0[3]), 4.5);
        }
        check("found code", t.code.text, over(t.code.bg, t.code.found, t.code.found.0[3]), 4.5);
        // Line numbers on a line's tone (coverage's, say) in the gutter, the caret's line's too
        for (name, tone) in [("success", t.code.line_success), ("warning", t.code.line_warning), ("danger", t.code.line_danger), ("info", t.code.line_info)] {
            let toned = over(t.code.gutter_bg, tone, tone.0[3]);
            check(&format!("line number on the {name} tone"), t.code.line_number, toned, 4.5);
            check(&format!("caret's line number on the {name} tone"), t.code.line_number_active, toned, 4.5);
            check(&format!("code on the {name} tone"), t.code.text, over(t.code.bg, tone, tone.0[3]), 4.5);
        }
        bad.extend(wrong);
        bad
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn colours_are_named_as_web_ui_names_them() {
        let p = Palette::from_hex(true, [0x101010, 0x202020, 0x303030, 0x404040, 0x505050, 0x606060, 0x707070]);
        let t = Theme::from_palette(&p, &Look::default());
        assert_eq!(t.named_color("primary"), Some(p.primary));
        assert_eq!(t.named_color("button"), Some(p.button));
        assert_eq!(t.named_color("danger"), Some(t.error.border));
        assert_eq!(t.named_color("nothing"), None);
        // (Without a palette, from the theme's own)
        assert_eq!(Theme::dark().named_color("primary"), Some(Theme::dark().accent));
    }

    /// The problems `Theme::unreadable` finds in `t`.
    pub(crate) fn unreadable(t: &Theme) -> Vec<String> {
        t.unreadable()
    }

    #[test]
    fn text_is_readable_on_every_background_it_is_drawn_on() {
        assert_eq!(unreadable(&Theme::dark()), Vec::<String>::new());
    }

    #[test]
    fn a_theme_made_from_faint_colours_is_made_readable() {
        // Pale yellow on white: nothing in it reads until moved toward black
        let pale = Palette::from_hex(false, [0xffffff, 0xfff3b0, 0xffe45e, 0xfffbe0, 0xfff1a0, 0xfff7c0, 0xffee88]);
        for segment in SegmentLook::ALL {
            for heading_style in [HeadingStyle::Plain, HeadingStyle::Solid, HeadingStyle::Gradient, HeadingStyle::Glow, HeadingStyle::Highlight, HeadingStyle::Shadow] {
                let t = Theme::from_palette(&pale, &Look { segment, heading_style, ..Default::default() });
                assert_eq!(unreadable(&t), Vec::<String>::new(), "{segment:?} {heading_style:?}");
            }
        }
        let night = Palette::from_hex(true, [0x000c18, 0x082050, 0x0b2a4a, 0x0b2a4a, 0x0b2a4a, 0x082050, 0x0b2a4a]);
        assert_eq!(unreadable(&Theme::from_palette(&night, &Look::default())), Vec::<String>::new());
    }

    /// Every heading style and segment look reads on dark palettes whose accents are faint
    /// (`night`) or bright (on `#333333`): a highlighted heading's backdrop is moved until the
    /// heading reads on it on both panels, and links on every background (2026-12-03: about
    /// 3.2:1 and 4.4:1).
    #[test]
    fn every_heading_style_and_links_read_on_dark_palettes() {
        let night = Palette::from_hex(true, [0x000c18, 0x082050, 0x0b2a4a, 0x0b2a4a, 0x0b2a4a, 0x082050, 0x0b2a4a]);
        let grey = Palette::from_hex(true, [0x333333, 0xffd54a, 0xffe082, 0x80cbc4, 0xb39ddb, 0xffab40, 0x4fc3f7]);
        for (name, p) in [("night", night), ("grey", grey)] {
            for segment in SegmentLook::ALL {
                for heading_style in [HeadingStyle::Plain, HeadingStyle::Solid, HeadingStyle::Gradient, HeadingStyle::Glow, HeadingStyle::Highlight, HeadingStyle::Shadow] {
                    let t = Theme::from_palette(&p, &Look { segment, heading_style, ..Default::default() });
                    assert_eq!(unreadable(&t), Vec::<String>::new(), "{name} {segment:?} {heading_style:?}");
                }
            }
        }
    }

    #[test]
    fn readable_moves_a_colour_only_as_far_as_it_must() {
        let bg = Color::WHITE;
        let dark_enough = hex(0x333333);
        assert_eq!(readable(dark_enough, &[bg], 4.5), dark_enough);
        let pale = hex(0xaaaaaa);
        let moved = readable(pale, &[bg], 4.5);
        assert!(contrast(moved, bg) >= 4.5);
        assert!(contrast(moved, bg) < 5.5, "not all the way to black");
    }

    #[test]
    fn readable_goes_whichever_way_reaches_the_contrast() {
        // Toward white can't reach 4.5 on #888888, but black reads on both
        let bgs = [hex(0x757575), hex(0x888888)];
        let moved = readable(hex(0x808080), &bgs, 4.5);
        assert!(bgs.iter().all(|b| contrast(moved, *b) >= 4.5), "{moved:?}");
        // The nearer way when both reach it: a light grey on mid grey goes to white
        let light = readable(hex(0xb0b0b0), &[hex(0x505050)], 4.5);
        assert!(contrast(light, hex(0x505050)) >= 4.5);
        assert!(luminance(light) > luminance(hex(0xb0b0b0)), "lightened, not darkened");
    }

    #[test]
    fn readable_reads_as_well_as_it_can_when_nothing_reaches_the_contrast() {
        // Nothing reads at 7 on both black and white: the best is a middle grey, not white
        // (which can't be seen on white at all)
        let bgs = [Color::BLACK, Color::WHITE];
        let moved = readable(hex(0xe0e0e0), &bgs, 7.0);
        let worst = |c: Color| bgs.iter().map(|b| contrast(c, *b)).fold(f32::MAX, f32::min);
        assert!(worst(moved) > 4.0, "{moved:?} reads at {}", worst(moved));
    }

    #[test]
    fn scaling_scales_every_size() {
        let t = Theme::dark();
        let big = t.scaled(2.0);
        assert_eq!(big.text_size, t.text_size * 2.0);
        assert_eq!(big.heading_size, t.heading_size * 2.0);
        assert_eq!(big.small_text_size, t.small_text_size * 2.0);
        assert_eq!(big.row_height, t.row_height * 2.0);
        assert_eq!(big.item_spacing, t.item_spacing * 2.0);
        assert_eq!(big.button_padding, t.button_padding * 2.0);
        assert_eq!(big.group_padding, t.group_padding * 2.0);
        assert_eq!(big.indent, t.indent * 2.0);
        assert_eq!(big.scrollbar_width, t.scrollbar_width * 2.0);
        assert_eq!(big.focus_ring_width, t.focus_ring_width * 2.0);
        // Colours stay as they were
        assert_eq!(big.text, t.text);
        assert_eq!(big.panel_bg, t.panel_bg);
    }

    #[test]
    fn accessibility_choices_change_the_theme() {
        let t = Theme::dark();
        assert_eq!(t.with_accessibility(&Accessibility::default()), t, "the defaults change nothing");
        let a = Accessibility { text_scale: 1.5, reduce_motion: true, underline_links: true, strong_focus: true, tooltips: false };
        let changed = t.with_accessibility(&a);
        assert_eq!(changed.text_size, t.text_size * 1.5);
        assert!(changed.reduce_motion && changed.underline_links);
        assert!(changed.focus_ring_width > t.focus_ring_width * 1.5 * 2.0);
        assert!(contrast(changed.focus_ring, t.panel_bg) > contrast(t.focus_ring, t.panel_bg));
        assert!(contrast(changed.focus_ring, t.panel_bg) >= 7.0);
        assert!(changed.tooltip_delay.is_infinite());
        // Scales outside Task Proxy's range are brought into it
        let huge = t.with_accessibility(&Accessibility { text_scale: 5.0, ..Default::default() });
        assert_eq!(huge.text_size, t.text_size * Accessibility::MAX_TEXT_SCALE);
    }

    #[test]
    fn with_motion_reduced_a_focused_field_asks_for_no_more_frames() {
        let mut h = crate::Harness::new_state(|ui, text: &mut String| {
            ui.text_edit(text, "Name");
        }, String::new());
        h.focus(crate::Role::TextInput, "Name");
        assert!(h.step().needs_repaint, "its caret blinks");
        h.ctx().theme.reduce_motion = true;
        for _ in 0..90 {
            assert!(!h.step().needs_repaint, "the caret stays on, with nothing to redraw");
        }
        assert!(h.get(crate::Role::TextInput, "Name").focused);
    }

    #[test]
    fn with_tooltips_off_none_shows_or_is_waited_for() {
        let mut h = crate::Harness::new(|ui| {
            let r = ui.button("Save");
            ui.tooltip(&r, "Saves the project");
        });
        let t = Theme::dark().with_accessibility(&Accessibility { tooltips: false, ..Default::default() });
        h.ctx().theme = t;
        h.hover(crate::Role::Button, "Save");
        let drawn = h.output().quads.len();
        for _ in 0..90 {
            assert!(!h.step().needs_repaint, "no tooltip is waiting");
        }
        assert_eq!(h.output().quads.len(), drawn, "and none was drawn");
        // The screen reader still has it as the button's description
        assert_eq!(h.get(crate::Role::Button, "Save").description.as_deref(), Some("Saves the project"));
    }

    #[test]
    fn messages_and_badges_are_readable_and_their_stripes_stand_out() {
        let t = Theme::dark();
        for v in [Variant::Info, Variant::Success, Variant::Warning, Variant::Error] {
            let c = t.variant(v);
            assert!(contrast(c.text, c.bg) >= 4.5, "{v:?} text: {}", contrast(c.text, c.bg));
            // (A stripe isn't text: 3:1 is enough for a mark to be seen, as for icons)
            assert!(contrast(c.border, c.bg) >= 3.0, "{v:?} stripe: {}", contrast(c.border, c.bg));
        }
        assert!(contrast(t.badge.text, t.badge.bg) >= 4.5, "badge: {}", contrast(t.badge.text, t.badge.bg));
    }

    #[test]
    fn a_scale_that_is_not_one_leaves_sizes_a_ui_can_be_laid_out_in() {
        let t = Theme::dark();
        for factor in [f32::INFINITY, f32::NAN, f32::MAX, -3.0, 0.0] {
            let scaled = t.scaled(factor);
            assert!(scaled.text_size.is_finite() && scaled.text_size > 0.0 && scaled.row_height.is_finite(), "{factor}: {}", scaled.text_size);
            let mut h = crate::Harness::new_state(|ui, v: &mut f32| {
                ui.heading("Lights");
                ui.button("Save");
                ui.slider(v, 0.0..=1.0, "Level");
            }, 0.5);
            h.ctx().theme = scaled;
            h.step();
            let r = h.get(crate::Role::Button, "Save").rect;
            assert!(r.min.x.is_finite() && r.max.y.is_finite(), "{factor}: {r:?}");
        }
    }

    #[test]
    fn the_default_theme_is_the_dark_one() {
        assert_eq!(Theme::default(), Theme::dark());
    }
}
