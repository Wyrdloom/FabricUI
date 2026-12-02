//! Colours, sizes and spacing for every widget.

use crate::geom::{Color, Vec2, vec2};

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

#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    pub panel_bg: Color,
    pub group_bg: Color,
    pub header_bg: Color,
    pub text: Color,
    pub weak_text: Color,
    pub strong_text: Color,
    pub accent: Color,
    pub separator: Color,
    pub field_bg: Color,
    pub field_bg_hovered: Color,
    pub field_border_focused: Color,
    pub selection: Color,
    pub scrollbar: Color,
    pub scrollbar_hovered: Color,
    pub tooltip_bg: Color,
    pub popup_bg: Color,

    pub button: ButtonStyle,
    /// Buttons that are switched on (selected tabs, toggles, segments).
    pub button_on: ButtonStyle,
    pub danger: ButtonStyle,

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
            separator: Color::rgb(0.25, 0.25, 0.29),
            field_bg: Color::rgb(0.075, 0.075, 0.09),
            field_bg_hovered: Color::rgb(0.095, 0.095, 0.115),
            field_border_focused: accent,
            selection: accent.alpha(0.45),
            scrollbar: Color::rgba(1.0, 1.0, 1.0, 0.16),
            scrollbar_hovered: Color::rgba(1.0, 1.0, 1.0, 0.3),
            tooltip_bg: Color::rgb(0.06, 0.06, 0.075),
            popup_bg: Color::rgb(0.12, 0.12, 0.145),
            button: ButtonStyle::from_color(Color::rgb(0.21, 0.21, 0.25), text),
            button_on: ButtonStyle::from_color(Color::rgb(0.22, 0.36, 0.62), Color::WHITE),
            danger: ButtonStyle::from_color(Color::rgb(0.55, 0.16, 0.16), Color::WHITE),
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
        }
    }
}

impl Default for Theme {
    fn default() -> Self {
        Theme::dark()
    }
}
