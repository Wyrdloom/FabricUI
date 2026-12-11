//! Task Proxy's 48 themes (with the `themes` feature): eight categories, each with three light
//! and three dark themes, every one with its own colours, heading font, texture, mark, heading
//! style and segment look.
//!
//! ```
//! # use fabric_ui::{Context, Theme};
//! let mut ctx = Context::new();
//! ctx.theme = Theme::named("Nocturne").unwrap();
//! assert_eq!(fabric_ui::themes::ALL.len(), 48);
//! ```
//!
//! The table (`table.rs`) is written by `tools/themes/generate.mjs` from Task Proxy's own, and
//! every colour drawn is worked out from each theme's seven by `Theme::from_palette`. Heading
//! fonts are the system's, so they show with the `system-fonts` feature.
//!
//! Themes written as data (Task Proxy's theme packages) name their parts as these do: a category
//! by `Category::id`, a heading font by its kind (`heading_font`), and their looks by
//! `HeadingStyle::named`, `Mark::named`, `Texture::named`, `SegmentLook::named` and
//! `Glows::named`, with `Theme::unreadable` to check they read well.

mod table;

use crate::theme::{Look, Palette, Theme};
pub use table::ALL;

/// The groups Task Proxy's theme picker shows its themes in.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Category {
    Classic,
    Colors,
    Organic,
    Electric,
    Earth,
    Sky,
    Space,
    Ocean,
}

impl Category {
    /// Every category, in the order Task Proxy shows them.
    pub const ALL: [Category; 8] = [Category::Classic, Category::Colors, Category::Organic, Category::Electric, Category::Earth, Category::Sky, Category::Space, Category::Ocean];

    /// Its name, as a picker shows it.
    pub fn name(self) -> &'static str {
        match self {
            Category::Classic => "Classic",
            Category::Colors => "Colors",
            Category::Organic => "Organic",
            Category::Electric => "Electric",
            Category::Earth => "Earth",
            Category::Sky => "Sky",
            Category::Space => "Space",
            Category::Ocean => "Ocean",
        }
    }

    /// Its id, as a theme written as data names it (`classic`, `ocean`): its name in lower case.
    pub fn id(self) -> &'static str {
        match self {
            Category::Classic => "classic",
            Category::Colors => "colors",
            Category::Organic => "organic",
            Category::Electric => "electric",
            Category::Earth => "earth",
            Category::Sky => "sky",
            Category::Space => "space",
            Category::Ocean => "ocean",
        }
    }

    /// The category with this id or name, ignoring case.
    pub fn from_id(id: &str) -> Option<Category> {
        let id = id.trim();
        Category::ALL.into_iter().find(|c| c.id().eq_ignore_ascii_case(id))
    }
}

/// The heading fonts of a kind (`"rounded"`, `"mono"`, `"elegant"`), by the name a theme written
/// as data gives them: each a list of the system's families, the first found drawn. Task Proxy's
/// themes use these.
pub fn heading_font(kind: &str) -> Option<&'static [&'static str]> {
    let kind = kind.trim();
    table::FONTS.iter().find(|(name, _)| name.eq_ignore_ascii_case(kind)).map(|(_, families)| *families)
}

/// The names of every kind of heading font, for `heading_font`.
pub fn heading_font_kinds() -> impl Iterator<Item = &'static str> {
    table::FONTS.iter().map(|(name, _)| *name)
}

/// One of Task Proxy's themes, as data: `theme()` makes the `Theme`.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ThemeEntry {
    /// The name Task Proxy saves it by (`nocturne`, `deep-sea`; `task-proxy` for the default).
    pub id: &'static str,
    /// The name shown (`Pastel Velvet`).
    pub name: &'static str,
    pub category: Category,
    pub dark: bool,
    /// Background, title, primary, secondary, tertiary, active and button, as `0xrrggbb`.
    pub colors: [u32; 7],
    pub look: Look,
}

impl ThemeEntry {
    /// The theme.
    pub fn theme(&self) -> Theme {
        Theme::from_palette(&Palette::from_hex(self.dark, self.colors), &self.look)
    }
}

/// The theme entry with this name or id, ignoring case.
pub fn entry(name: &str) -> Option<&'static ThemeEntry> {
    let name = name.trim();
    ALL.iter().find(|t| t.name.eq_ignore_ascii_case(name) || t.id.eq_ignore_ascii_case(name))
}

/// The themes in `category`, light then dark, each in the order listed.
pub fn in_category(category: Category) -> impl Iterator<Item = &'static ThemeEntry> {
    let of = move |dark: bool| ALL.iter().filter(move |t| t.category == category && t.dark == dark);
    of(false).chain(of(true))
}

impl Theme {
    /// One of Task Proxy's themes by its name or id, ignoring case (`"Deep Sea"`,
    /// `"deep-sea"`).
    pub fn named(name: &str) -> Option<Theme> {
        entry(name).map(ThemeEntry::theme)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each category is found by its id, in any case, and has its name; heading fonts are found by
    /// their kind, as a theme written as data names them.
    #[test]
    fn categories_and_heading_fonts_are_found_by_name() {
        for c in Category::ALL {
            assert_eq!(Category::from_id(c.id()), Some(c));
            assert_eq!(c.id(), c.name().to_lowercase());
        }
        assert_eq!(Category::from_id("Deep Space"), None);
        assert_eq!(heading_font("Mono").and_then(|f| f.last()).copied(), Some("monospace"));
        assert_eq!(heading_font("pixel"), None);
        assert_eq!(heading_font_kinds().count(), 11);
        assert!(heading_font_kinds().all(|k| heading_font(k).is_some()));
    }

    #[test]
    fn each_category_has_its_name() {
        let names: Vec<&str> = Category::ALL.iter().map(|c| c.name()).collect();
        assert_eq!(names, ["Classic", "Colors", "Organic", "Electric", "Earth", "Sky", "Space", "Ocean"]);
    }
    use crate::look::{HeadingStyle, SegmentLook};
    use crate::theme::tests::unreadable;
    use std::collections::HashSet;

    #[test]
    fn there_are_48_themes_with_names_of_their_own() {
        assert_eq!(ALL.len(), 48);
        let names: HashSet<String> = ALL.iter().map(|t| t.name.to_lowercase()).collect();
        let ids: HashSet<&str> = ALL.iter().map(|t| t.id).collect();
        assert_eq!(names.len(), 48);
        assert_eq!(ids.len(), 48);
    }

    #[test]
    fn each_category_has_three_light_and_three_dark_themes() {
        for c in Category::ALL {
            let dark = in_category(c).filter(|t| t.dark).count();
            let light = in_category(c).filter(|t| !t.dark).count();
            assert_eq!((light, dark), (3, 3), "{c:?}");
        }
    }

    #[test]
    fn categories_list_their_light_themes_before_their_dark_ones() {
        for c in Category::ALL {
            let dark: Vec<bool> = in_category(c).map(|t| t.dark).collect();
            assert_eq!(dark, [false, false, false, true, true, true], "{c:?}");
            // Each half keeps the table's order
            let listed: Vec<&str> = ALL.iter().filter(|t| t.category == c && t.dark).map(|t| t.id).collect();
            let shown: Vec<&str> = in_category(c).filter(|t| t.dark).map(|t| t.id).collect();
            assert_eq!(shown, listed, "{c:?}");
        }
    }

    #[test]
    fn themes_are_found_by_name_or_id() {
        assert_eq!(entry("Pastel Velvet").unwrap().id, "velvet");
        assert_eq!(entry("deep-sea").unwrap().name, "Deep Sea");
        assert_eq!(entry("  NOCTURNE ").unwrap().id, "nocturne");
        assert!(entry("No Such Theme").is_none());
        let t = Theme::named("Nocturne").unwrap();
        assert_eq!(t, entry("nocturne").unwrap().theme());
        assert!(t.is_dark());
        assert!(!Theme::named("Daylight").unwrap().is_dark());
        // Each one's look is carried into its theme
        let neon = Theme::named("Neon").unwrap();
        assert_eq!((neon.segment, neon.heading_style, neon.heading_caps), (SegmentLook::Neon, HeadingStyle::Glow, true));
        assert!(!neon.heading_family.is_empty() && neon.mark.is_some() && neon.texture.is_some());
        // The default is Web UI's own look: nothing beyond its colours
        let plain = Theme::named("Task Proxy").unwrap();
        assert_eq!((plain.segment, plain.heading_style, plain.mark, plain.texture), (SegmentLook::Plain, HeadingStyle::Plain, None, None));
    }

    #[test]
    fn themes_carry_task_proxys_glows_confetti_gradient_and_spaced_capitals() {
        use crate::look::{Glows, Texture};
        let glows = |name: &str| Theme::named(name).unwrap().glows;
        assert_eq!((glows("Neon"), glows("Nocturne"), glows("Daylight"), glows("Graphite")), (Glows::Bottom, Glows::Top, Glows::Both, Glows::None));
        // Confetti in four of the palette's colours
        let confetti = Theme::named("Confetti").unwrap();
        assert_eq!(confetti.texture, Some(Texture::Confetti));
        let p = confetti.palette.unwrap();
        let colors = confetti.texture_colors.unwrap().map(|c| c.alpha(1.0));
        assert_eq!(colors, [p.primary, p.tertiary, p.active, p.button]);
        // The angled look's groups run from one tint to another; others are flat
        assert!(Theme::named("Prism").unwrap().group_gradient.is_some());
        assert!(Theme::named("Nocturne").unwrap().group_gradient.is_none());
        // Headings in capitals are spaced out, others not
        assert!(Theme::named("Neon").unwrap().heading_spacing > 0.0);
        assert_eq!(Theme::named("Nocturne").unwrap().heading_spacing, 0.0);
    }

    #[test]
    fn text_is_readable_in_every_theme() {
        let bad: Vec<String> = ALL.iter().flat_map(|t| unreadable(&t.theme()).into_iter().map(move |b| format!("{}: {b}", t.name))).collect();
        assert_eq!(bad, Vec::<String>::new());
    }

    #[test]
    fn every_theme_keeps_its_colours_readable_when_scaled_and_made_accessible() {
        let a = crate::theme::Accessibility { text_scale: 1.6, strong_focus: true, ..Default::default() };
        for t in &ALL {
            let theme = t.theme().with_accessibility(&a);
            assert_eq!(unreadable(&theme), Vec::<String>::new(), "{}", t.name);
        }
    }
}
