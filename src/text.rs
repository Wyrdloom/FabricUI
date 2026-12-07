//! Fonts, the glyph atlas and text layout: Fabric Text's (see its documentation for what each
//! feature adds: `bidi`, `arabic`, `color-emoji`, `system-fonts`, or all of them as `intl`).

pub use fabric_text::{Atlas, AtlasHeld, AtlasUpdate, DEFAULT_FONT, Decoration, DecorationKind, FontId, Fonts, Galley, PlacedGlyph, Row, SharedGalley, SpanStyle, cluster_starts};

/// Fonts for unit tests: never the system's (`set_system_fonts(false)`), so a test needs no
/// fonts installed and draws the same on every machine, whatever features are on. A context
/// made in a unit test (`Context::new`) starts with these.
#[cfg(test)]
pub(crate) fn test_fonts() -> Fonts {
    let mut fonts = Fonts::new();
    fonts.set_system_fonts(false);
    fonts
}

#[cfg(test)]
mod tests {
    use crate::context::Context;
    use crate::geom::{Rect, vec2};
    use crate::input::UiInput;

    #[test]
    fn text_left_out_for_want_of_room_asks_for_a_frame_later_and_is_drawn_then() {
        let mut ctx = Context::new();
        let mut fonts = crate::text::test_fonts();
        fonts.set_system_fonts(false);
        ctx.fonts = fonts;
        let all: String = ('!'..='~').collect();
        let few: String = all.chars().skip(74).collect();
        let frame = |ctx: &mut Context, time: f64, text: &str| {
            ctx.begin_frame(UiInput { time, ..Default::default() });
            let mut ui = ctx.ui(Rect::from_min_size(vec2(0.0, 0.0), vec2(4000.0, 4000.0)), "text");
            let g = ui.ctx.fonts.layout_shared(text, crate::text::FontId::DEFAULT, 700.0, None);
            let drawn = g.glyphs.iter().filter(|g| g.atlas[2] > g.atlas[0]).count();
            ui.paint_galley(vec2(0.0, 0.0), &g, crate::geom::Color::WHITE);
            drop(ui);
            (ctx.end_frame(), drawn)
        };
        let (out, _) = frame(&mut ctx, 1.0, &all);
        assert!(out.needs_repaint, "the atlas starts again at the next frame");
        let (out, drawn) = frame(&mut ctx, 1.02, &all);
        assert!(drawn < all.chars().count(), "some left out");
        assert!(!out.needs_repaint, "nothing to draw at once");
        let after = out.repaint_after.expect("a frame wanted later");
        assert!(after > 0.0 && after < 1.0, "{after}");
        assert_eq!(out.repaint_delay(), Some(std::time::Duration::from_millis((after * 1000.0).ceil() as u64)));
        // Nothing happens until then: the frame drawn then (with less on screen) draws it all
        let (out, drawn) = frame(&mut ctx, 1.02 + after, &few);
        assert_eq!(drawn, few.chars().count());
        assert_eq!(out.repaint_after, None, "nothing waits");
        assert_eq!(out.repaint_delay(), None);
    }
}
