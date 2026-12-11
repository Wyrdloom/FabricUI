// Task Proxy's themes, written by tools/themes/generate.mjs from the tables in tools/themes/themes.mjs. Don't
// change it here: change those tables and run the script again.

use super::{Category, ThemeEntry};
use crate::look::{Glows, HeadingStyle, Mark, SegmentLook, Texture};
use crate::theme::Look;

/// The rounded heading fonts: Nunito, Varela Round, Arial Rounded MT Bold, Segoe UI, system-ui, sans-serif.
const ROUNDED: &[&str] = &["Nunito", "Varela Round", "Arial Rounded MT Bold", "Segoe UI", "system-ui", "sans-serif"];
/// The geometric heading fonts: Futura, Century Gothic, Avenir Next, Trebuchet MS, system-ui, sans-serif.
const GEOMETRIC: &[&str] = &["Futura", "Century Gothic", "Avenir Next", "Trebuchet MS", "system-ui", "sans-serif"];
/// The serif heading fonts: Palatino Linotype, Book Antiqua, Palatino, URW Palladio L, Georgia, serif.
const SERIF: &[&str] = &["Palatino Linotype", "Book Antiqua", "Palatino", "URW Palladio L", "Georgia", "serif"];
/// The chiseled heading fonts: Copperplate, Copperplate Gothic Light, Trajan Pro, Palatino Linotype, Georgia, serif.
const CHISELED: &[&str] = &["Copperplate", "Copperplate Gothic Light", "Trajan Pro", "Palatino Linotype", "Georgia", "serif"];
/// The hand heading fonts: Segoe Print, Bradley Hand, Chalkboard SE, Comic Neue, Comic Sans MS, cursive.
const HAND: &[&str] = &["Segoe Print", "Bradley Hand", "Chalkboard SE", "Comic Neue", "Comic Sans MS", "cursive"];
/// The mono heading fonts: Cascadia Code, SF Mono, Menlo, Consolas, DejaVu Sans Mono, monospace.
const MONO: &[&str] = &["Cascadia Code", "SF Mono", "Menlo", "Consolas", "DejaVu Sans Mono", "monospace"];
/// The tech heading fonts: Bahnschrift, DIN Alternate, Roboto Condensed, Arial Narrow, system-ui, sans-serif.
const TECH: &[&str] = &["Bahnschrift", "DIN Alternate", "Roboto Condensed", "Arial Narrow", "system-ui", "sans-serif"];
/// The slab heading fonts: Rockwell, Roboto Slab, Clarendon, Courier New, Georgia, serif.
const SLAB: &[&str] = &["Rockwell", "Roboto Slab", "Clarendon", "Courier New", "Georgia", "serif"];
/// The humanist heading fonts: Optima, Candara, Segoe UI, Fira Sans, system-ui, sans-serif.
const HUMANIST: &[&str] = &["Optima", "Candara", "Segoe UI", "Fira Sans", "system-ui", "sans-serif"];
/// The poster heading fonts: Impact, Haettenschweiler, Arial Black, Franklin Gothic Heavy, sans-serif.
const POSTER: &[&str] = &["Impact", "Haettenschweiler", "Arial Black", "Franklin Gothic Heavy", "sans-serif"];
/// The elegant heading fonts: Didot, Bodoni MT, Bodoni 72, Libre Bodoni, Georgia, serif.
const ELEGANT: &[&str] = &["Didot", "Bodoni MT", "Bodoni 72", "Libre Bodoni", "Georgia", "serif"];
/// Every kind of heading font, by the name a theme written as data gives it.
pub(super) const FONTS: [(&str, &[&str]); 11] = [("rounded", ROUNDED), ("geometric", GEOMETRIC), ("serif", SERIF), ("chiseled", CHISELED), ("hand", HAND), ("mono", MONO), ("tech", TECH), ("slab", SLAB), ("humanist", HUMANIST), ("poster", POSTER), ("elegant", ELEGANT)];

/// Every theme, by category, each category's three light and three dark together.
pub const ALL: [ThemeEntry; 48] = [
    ThemeEntry {
        id: "task-proxy",
        name: "Task Proxy",
        category: Category::Classic,
        dark: true,
        colors: [0x333333, 0x1878af, 0x5e0592, 0x0c2ec2, 0x7d0b77, 0x1f705c, 0x1878af],
        look: Look { heading_family: &[], heading_caps: false, heading_style: HeadingStyle::Plain, mark: None, texture: None, segment: SegmentLook::Plain, glows: Glows::None },
    },
    ThemeEntry {
        id: "graphite",
        name: "Graphite",
        category: Category::Classic,
        dark: true,
        colors: [0x282c34, 0x21252b, 0x61afef, 0x3e4451, 0xc678dd, 0x98c379, 0x528bff],
        look: Look { heading_family: HAND, heading_caps: false, heading_style: HeadingStyle::Solid, mark: Some(Mark::Squiggle), texture: Some(Texture::Hatch), segment: SegmentLook::Sketch, glows: Glows::None },
    },
    ThemeEntry {
        id: "charcoal",
        name: "Charcoal",
        category: Category::Classic,
        dark: true,
        colors: [0x2b2b2b, 0x3c3f41, 0x4a88c7, 0x45494a, 0x9876aa, 0x6a8759, 0x365880],
        look: Look { heading_family: CHISELED, heading_caps: true, heading_style: HeadingStyle::Solid, mark: Some(Mark::Diamond), texture: Some(Texture::Noise), segment: SegmentLook::Carved, glows: Glows::None },
    },
    ThemeEntry {
        id: "daylight",
        name: "Daylight",
        category: Category::Classic,
        dark: false,
        colors: [0xf4f5f7, 0x1e5fa8, 0x3b4fd8, 0xdde3ec, 0xb4237d, 0x0f766e, 0x1d4ed8],
        look: Look { heading_family: ROUNDED, heading_caps: false, heading_style: HeadingStyle::Gradient, mark: Some(Mark::Diamond), texture: Some(Texture::Dots), segment: SegmentLook::Card, glows: Glows::Both },
    },
    ThemeEntry {
        id: "porcelain",
        name: "Porcelain",
        category: Category::Classic,
        dark: false,
        colors: [0xfafafa, 0x383a42, 0x4078f2, 0xe5e5e6, 0xa626a4, 0x50a14f, 0x0184bc],
        look: Look { heading_family: ELEGANT, heading_caps: false, heading_style: HeadingStyle::Solid, mark: Some(Mark::Rule), texture: Some(Texture::Tiles), segment: SegmentLook::Paper, glows: Glows::None },
    },
    ThemeEntry {
        id: "linen",
        name: "Linen",
        category: Category::Classic,
        dark: false,
        colors: [0xffffff, 0x24292f, 0x0969da, 0xeaeef2, 0x8250df, 0x1a7f37, 0x2da44e],
        look: Look { heading_family: SERIF, heading_caps: false, heading_style: HeadingStyle::Solid, mark: Some(Mark::Quill), texture: Some(Texture::Noise), segment: SegmentLook::Paper, glows: Glows::None },
    },
    ThemeEntry {
        id: "velvet",
        name: "Pastel Velvet",
        category: Category::Colors,
        dark: true,
        colors: [0x1e1e2e, 0x313244, 0xcba6f7, 0x45475a, 0xf5c2e7, 0xa6e3a1, 0x89b4fa],
        look: Look { heading_family: ROUNDED, heading_caps: false, heading_style: HeadingStyle::Gradient, mark: Some(Mark::Circle), texture: Some(Texture::Dots), segment: SegmentLook::Pill, glows: Glows::Both },
    },
    ThemeEntry {
        id: "nocturne",
        name: "Nocturne",
        category: Category::Colors,
        dark: true,
        colors: [0x282a36, 0x44475a, 0xbd93f9, 0x3a3c4e, 0xff79c6, 0x50fa7b, 0x8be9fd],
        look: Look { heading_family: GEOMETRIC, heading_caps: false, heading_style: HeadingStyle::Gradient, mark: Some(Mark::Cube), texture: Some(Texture::Iso), segment: SegmentLook::Glass, glows: Glows::Top },
    },
    ThemeEntry {
        id: "prism",
        name: "Prism",
        category: Category::Colors,
        dark: true,
        colors: [0x1b1b29, 0x2d1b4e, 0xff6b6b, 0x3b3b55, 0xffd93d, 0x6bcb77, 0x4d96ff],
        look: Look { heading_family: POSTER, heading_caps: false, heading_style: HeadingStyle::Gradient, mark: Some(Mark::Triangle), texture: Some(Texture::Triangles), segment: SegmentLook::Angled, glows: Glows::Both },
    },
    ThemeEntry {
        id: "meringue",
        name: "Pastel Meringue",
        category: Category::Colors,
        dark: false,
        colors: [0xeff1f5, 0xdce0e8, 0x8839ef, 0xccd0da, 0xea76cb, 0x40a02b, 0x1e66f5],
        look: Look { heading_family: ROUNDED, heading_caps: false, heading_style: HeadingStyle::Gradient, mark: Some(Mark::Circle), texture: Some(Texture::Dots), segment: SegmentLook::Pill, glows: Glows::Top },
    },
    ThemeEntry {
        id: "sherbet",
        name: "Sherbet",
        category: Category::Colors,
        dark: false,
        colors: [0xfff7f0, 0xff8c69, 0xe85d75, 0xffe3d3, 0x7a5cfa, 0x2fa36b, 0xf97316],
        look: Look { heading_family: ROUNDED, heading_caps: false, heading_style: HeadingStyle::Highlight, mark: Some(Mark::Drop), texture: Some(Texture::Halftone), segment: SegmentLook::Pill, glows: Glows::None },
    },
    ThemeEntry {
        id: "confetti",
        name: "Confetti",
        category: Category::Colors,
        dark: false,
        colors: [0xfbfbff, 0x5b2a86, 0xe63946, 0xe9e7f5, 0x2a9d8f, 0xf4a261, 0x3a86ff],
        look: Look { heading_family: GEOMETRIC, heading_caps: false, heading_style: HeadingStyle::Solid, mark: Some(Mark::Star), texture: Some(Texture::Confetti), segment: SegmentLook::Comic, glows: Glows::None },
    },
    ThemeEntry {
        id: "forest",
        name: "Forest",
        category: Category::Organic,
        dark: true,
        colors: [0x17201b, 0x2f5d3a, 0x3f7d4e, 0x4b5d43, 0xa16207, 0x4d7c0f, 0x15803d],
        look: Look { heading_family: HUMANIST, heading_caps: false, heading_style: HeadingStyle::Solid, mark: Some(Mark::Leaf), texture: Some(Texture::Leaves), segment: SegmentLook::Organic, glows: Glows::Top },
    },
    ThemeEntry {
        id: "moss",
        name: "Moss",
        category: Category::Organic,
        dark: true,
        colors: [0x2d353b, 0x3d484d, 0xa7c080, 0x475258, 0xdbbc7f, 0x83c092, 0x7fbbb3],
        look: Look { heading_family: HUMANIST, heading_caps: false, heading_style: HeadingStyle::Gradient, mark: Some(Mark::Sprout), texture: Some(Texture::Topo), segment: SegmentLook::Organic, glows: Glows::None },
    },
    ThemeEntry {
        id: "rosewood",
        name: "Rosewood",
        category: Category::Organic,
        dark: true,
        colors: [0x191724, 0x26233a, 0xebbcba, 0x2a273f, 0xc4a7e7, 0x9ccfd8, 0x31748f],
        look: Look { heading_family: ELEGANT, heading_caps: false, heading_style: HeadingStyle::Gradient, mark: Some(Mark::Flower), texture: Some(Texture::Petals), segment: SegmentLook::Glass, glows: Glows::Both },
    },
    ThemeEntry {
        id: "sage",
        name: "Sage",
        category: Category::Organic,
        dark: false,
        colors: [0xfdf6e3, 0x6c8a24, 0x8da101, 0xefebd4, 0xdf69ba, 0x35a77c, 0x3a94c5],
        look: Look { heading_family: HUMANIST, heading_caps: false, heading_style: HeadingStyle::Solid, mark: Some(Mark::Leaf), texture: Some(Texture::Leaves), segment: SegmentLook::Organic, glows: Glows::None },
    },
    ThemeEntry {
        id: "blush",
        name: "Blush",
        category: Category::Organic,
        dark: false,
        colors: [0xfaf4ed, 0x907aa9, 0xd7827e, 0xf2e9e1, 0xb4637a, 0x56949f, 0x286983],
        look: Look { heading_family: ELEGANT, heading_caps: false, heading_style: HeadingStyle::Solid, mark: Some(Mark::Flower), texture: Some(Texture::Petals), segment: SegmentLook::Paper, glows: Glows::Top },
    },
    ThemeEntry {
        id: "meadow",
        name: "Meadow",
        category: Category::Organic,
        dark: false,
        colors: [0xf6faef, 0x3f6212, 0x65a30d, 0xe3eed3, 0xc2410c, 0x0f766e, 0x4d7c0f],
        look: Look { heading_family: ROUNDED, heading_caps: false, heading_style: HeadingStyle::Solid, mark: Some(Mark::Sprout), texture: Some(Texture::Hatch), segment: SegmentLook::Organic, glows: Glows::None },
    },
    ThemeEntry {
        id: "neon",
        name: "Neon",
        category: Category::Electric,
        dark: true,
        colors: [0x262335, 0x241b2f, 0xff7edb, 0x34294f, 0x36f9f6, 0x72f1b8, 0xfe4450],
        look: Look { heading_family: TECH, heading_caps: true, heading_style: HeadingStyle::Glow, mark: Some(Mark::Bolt), texture: Some(Texture::Grid), segment: SegmentLook::Neon, glows: Glows::Bottom },
    },
    ThemeEntry {
        id: "cyber",
        name: "Cyber",
        category: Category::Electric,
        dark: true,
        colors: [0x0d0221, 0x261447, 0xf706cf, 0x2e2157, 0x00f0ff, 0x00ff9f, 0xfd1d53],
        look: Look { heading_family: MONO, heading_caps: false, heading_style: HeadingStyle::Glow, mark: Some(Mark::Chip), texture: Some(Texture::Circuit), segment: SegmentLook::Angled, glows: Glows::Top },
    },
    ThemeEntry {
        id: "voltage",
        name: "Voltage",
        category: Category::Electric,
        dark: true,
        colors: [0x101418, 0x1c2128, 0xf5d000, 0x2a3038, 0x00e5ff, 0x7cff4f, 0xff5e00],
        look: Look { heading_family: POSTER, heading_caps: false, heading_style: HeadingStyle::Solid, mark: Some(Mark::Bolt), texture: Some(Texture::Stripes), segment: SegmentLook::Ruled, glows: Glows::None },
    },
    ThemeEntry {
        id: "highlighter",
        name: "Highlighter",
        category: Category::Electric,
        dark: false,
        colors: [0xfffdf0, 0xe6007a, 0x0077ff, 0xfff3b0, 0x9b00e8, 0x00a86b, 0xff4500],
        look: Look { heading_family: HAND, heading_caps: false, heading_style: HeadingStyle::Highlight, mark: Some(Mark::Marker), texture: Some(Texture::Ruled), segment: SegmentLook::Sketch, glows: Glows::None },
    },
    ThemeEntry {
        id: "circuit",
        name: "Circuit",
        category: Category::Electric,
        dark: false,
        colors: [0xf0fff7, 0x00664f, 0x00a37a, 0xd4f5e6, 0xff2e88, 0x0077b6, 0x00875f],
        look: Look { heading_family: MONO, heading_caps: false, heading_style: HeadingStyle::Solid, mark: Some(Mark::Chip), texture: Some(Texture::Circuit), segment: SegmentLook::Dashed, glows: Glows::None },
    },
    ThemeEntry {
        id: "pop-art",
        name: "Pop Art",
        category: Category::Electric,
        dark: false,
        colors: [0xfffef5, 0x1d1d1d, 0xff1f5a, 0xffe45e, 0x2b59c3, 0x00a676, 0xff6f00],
        look: Look { heading_family: POSTER, heading_caps: false, heading_style: HeadingStyle::Shadow, mark: Some(Mark::Burst), texture: Some(Texture::Halftone), segment: SegmentLook::Comic, glows: Glows::None },
    },
    ThemeEntry {
        id: "gravel",
        name: "Gravel",
        category: Category::Earth,
        dark: true,
        colors: [0x282828, 0x3c3836, 0xd79921, 0x504945, 0xb16286, 0x98971a, 0x458588],
        look: Look { heading_family: SLAB, heading_caps: false, heading_style: HeadingStyle::Solid, mark: Some(Mark::Mountain), texture: Some(Texture::Noise), segment: SegmentLook::Carved, glows: Glows::None },
    },
    ThemeEntry {
        id: "clay",
        name: "Clay",
        category: Category::Earth,
        dark: true,
        colors: [0x2a201b, 0x4a2f24, 0xc96f3b, 0x4a3a31, 0x7f9c6b, 0xb58a3a, 0xa4532c],
        look: Look { heading_family: SLAB, heading_caps: false, heading_style: HeadingStyle::Solid, mark: Some(Mark::Tile), texture: Some(Texture::Noise), segment: SegmentLook::Carved, glows: Glows::Top },
    },
    ThemeEntry {
        id: "espresso",
        name: "Espresso",
        category: Category::Earth,
        dark: true,
        colors: [0x1f1712, 0x3b2a20, 0xc8a27a, 0x3a2c23, 0x8c6a9b, 0x7a9a65, 0xa0703f],
        look: Look { heading_family: ELEGANT, heading_caps: false, heading_style: HeadingStyle::Gradient, mark: Some(Mark::Bean), texture: Some(Texture::Grain), segment: SegmentLook::Card, glows: Glows::None },
    },
    ThemeEntry {
        id: "paper",
        name: "Paper",
        category: Category::Earth,
        dark: false,
        colors: [0xf6f1e7, 0x7a4b2a, 0x8a4b2f, 0xe8dfcf, 0x44606f, 0x2f6b4f, 0x6b4226],
        look: Look { heading_family: SERIF, heading_caps: false, heading_style: HeadingStyle::Solid, mark: Some(Mark::Quill), texture: Some(Texture::Noise), segment: SegmentLook::Paper, glows: Glows::None },
    },
    ThemeEntry {
        id: "sand",
        name: "Sand",
        category: Category::Earth,
        dark: false,
        colors: [0xfbf1c7, 0x7c6f64, 0xb57614, 0xebdbb2, 0x8f3f71, 0x79740e, 0x076678],
        look: Look { heading_family: HUMANIST, heading_caps: false, heading_style: HeadingStyle::Solid, mark: Some(Mark::Sun), texture: Some(Texture::Dunes), segment: SegmentLook::Card, glows: Glows::Top },
    },
    ThemeEntry {
        id: "terracotta",
        name: "Terracotta",
        category: Category::Earth,
        dark: false,
        colors: [0xfbf3ee, 0x9a3412, 0xc2410c, 0xf3dfd3, 0x4d6a52, 0xa16207, 0x7c2d12],
        look: Look { heading_family: SLAB, heading_caps: false, heading_style: HeadingStyle::Solid, mark: Some(Mark::Tile), texture: Some(Texture::Tiles), segment: SegmentLook::Carved, glows: Glows::None },
    },
    ThemeEntry {
        id: "twilight",
        name: "Twilight",
        category: Category::Sky,
        dark: true,
        colors: [0x1a1b26, 0x24283b, 0x7aa2f7, 0x292e42, 0xbb9af7, 0x9ece6a, 0x2ac3de],
        look: Look { heading_family: GEOMETRIC, heading_caps: false, heading_style: HeadingStyle::Gradient, mark: Some(Mark::Moon), texture: Some(Texture::Stars), segment: SegmentLook::Glass, glows: Glows::Both },
    },
    ThemeEntry {
        id: "storm",
        name: "Storm",
        category: Category::Sky,
        dark: true,
        colors: [0x24283b, 0x1f2335, 0x7dcfff, 0x3b4261, 0xff9e64, 0x73daca, 0x3d59a1],
        look: Look { heading_family: TECH, heading_caps: true, heading_style: HeadingStyle::Solid, mark: Some(Mark::Stormcloud), texture: Some(Texture::Rain), segment: SegmentLook::Ruled, glows: Glows::Top },
    },
    ThemeEntry {
        id: "aurora",
        name: "Aurora",
        category: Category::Sky,
        dark: true,
        colors: [0x2e3440, 0x3b4252, 0x88c0d0, 0x434c5e, 0xb48ead, 0xa3be8c, 0x5e81ac],
        look: Look { heading_family: HUMANIST, heading_caps: false, heading_style: HeadingStyle::Gradient, mark: Some(Mark::Wave), texture: Some(Texture::Waves), segment: SegmentLook::Glass, glows: Glows::Both },
    },
    ThemeEntry {
        id: "sky",
        name: "Sky",
        category: Category::Sky,
        dark: false,
        colors: [0xeef5fb, 0x0e7490, 0x0369a1, 0xd6e6f3, 0x7c3aed, 0x047857, 0x0284c7],
        look: Look { heading_family: ROUNDED, heading_caps: false, heading_style: HeadingStyle::Solid, mark: Some(Mark::Cloud), texture: Some(Texture::Bubbles), segment: SegmentLook::Pill, glows: Glows::Both },
    },
    ThemeEntry {
        id: "dawn",
        name: "Dawn",
        category: Category::Sky,
        dark: false,
        colors: [0xfff8f2, 0xc2410c, 0xe76f51, 0xfde8da, 0x6d5bd0, 0x2a9d8f, 0xf4a261],
        look: Look { heading_family: ELEGANT, heading_caps: false, heading_style: HeadingStyle::Gradient, mark: Some(Mark::Sun), texture: Some(Texture::Dunes), segment: SegmentLook::Card, glows: Glows::Top },
    },
    ThemeEntry {
        id: "cirrus",
        name: "Cirrus",
        category: Category::Sky,
        dark: false,
        colors: [0xf5f8fc, 0x4c6a92, 0x3d7bd9, 0xe2e9f3, 0x8e5bd6, 0x2f9e7a, 0x5a8fd8],
        look: Look { heading_family: HUMANIST, heading_caps: false, heading_style: HeadingStyle::Solid, mark: Some(Mark::Feather), texture: Some(Texture::Waves), segment: SegmentLook::Glass, glows: Glows::Top },
    },
    ThemeEntry {
        id: "midnight",
        name: "Midnight",
        category: Category::Space,
        dark: true,
        colors: [0x0f1724, 0x1f3a5f, 0x2563eb, 0x334155, 0x7c3aed, 0x0d9488, 0x0369a1],
        look: Look { heading_family: GEOMETRIC, heading_caps: false, heading_style: HeadingStyle::Gradient, mark: Some(Mark::Planet), texture: Some(Texture::Stars), segment: SegmentLook::Glass, glows: Glows::Both },
    },
    ThemeEntry {
        id: "nebula",
        name: "Nebula",
        category: Category::Space,
        dark: true,
        colors: [0x292d3e, 0x1f2233, 0xc792ea, 0x34394f, 0x82aaff, 0xc3e88d, 0xf07178],
        look: Look { heading_family: GEOMETRIC, heading_caps: false, heading_style: HeadingStyle::Gradient, mark: Some(Mark::Sparkle), texture: Some(Texture::Stars), segment: SegmentLook::Glass, glows: Glows::Both },
    },
    ThemeEntry {
        id: "nightjar",
        name: "Nightjar",
        category: Category::Space,
        dark: true,
        colors: [0x011627, 0x0b2942, 0x7fdbca, 0x1d3b53, 0xc792ea, 0xaddb67, 0x82aaff],
        look: Look { heading_family: ROUNDED, heading_caps: false, heading_style: HeadingStyle::Solid, mark: Some(Mark::Moon), texture: Some(Texture::Stars), segment: SegmentLook::Card, glows: Glows::Top },
    },
    ThemeEntry {
        id: "stardust",
        name: "Stardust",
        category: Category::Space,
        dark: false,
        colors: [0xf5f3ff, 0x4c1d95, 0x6d28d9, 0xe4defc, 0xdb2777, 0x059669, 0x4f46e5],
        look: Look { heading_family: GEOMETRIC, heading_caps: false, heading_style: HeadingStyle::Gradient, mark: Some(Mark::Sparkle), texture: Some(Texture::Stars), segment: SegmentLook::Card, glows: Glows::Both },
    },
    ThemeEntry {
        id: "lunar",
        name: "Lunar",
        category: Category::Space,
        dark: false,
        colors: [0xf4f5f7, 0x3b4252, 0x5e81ac, 0xe5e9f0, 0xb48ead, 0x4c8a5f, 0x4c566a],
        look: Look { heading_family: TECH, heading_caps: true, heading_style: HeadingStyle::Solid, mark: Some(Mark::Moon), texture: Some(Texture::Craters), segment: SegmentLook::Carved, glows: Glows::None },
    },
    ThemeEntry {
        id: "comet",
        name: "Comet",
        category: Category::Space,
        dark: false,
        colors: [0xf7f9fd, 0x1e3a8a, 0x2563eb, 0xe0e7ff, 0xf97316, 0x0d9488, 0x1d4ed8],
        look: Look { heading_family: GEOMETRIC, heading_caps: false, heading_style: HeadingStyle::Gradient, mark: Some(Mark::Comet), texture: Some(Texture::Streaks), segment: SegmentLook::Angled, glows: Glows::Top },
    },
    ThemeEntry {
        id: "deep-sea",
        name: "Deep Sea",
        category: Category::Ocean,
        dark: true,
        colors: [0x0f1e2e, 0x123a52, 0x2ec4b6, 0x1d3447, 0xff9f1c, 0x3bceac, 0x1f6f8b],
        look: Look { heading_family: HUMANIST, heading_caps: false, heading_style: HeadingStyle::Gradient, mark: Some(Mark::Drop), texture: Some(Texture::Waves), segment: SegmentLook::Glass, glows: Glows::Bottom },
    },
    ThemeEntry {
        id: "abyss",
        name: "Abyss",
        category: Category::Ocean,
        dark: true,
        colors: [0x000c18, 0x082050, 0x6688cc, 0x0b2a4a, 0x9966b8, 0x22aa44, 0x225588],
        look: Look { heading_family: GEOMETRIC, heading_caps: false, heading_style: HeadingStyle::Glow, mark: Some(Mark::Drop), texture: Some(Texture::Bubbles), segment: SegmentLook::Glass, glows: Glows::Bottom },
    },
    ThemeEntry {
        id: "reef",
        name: "Reef",
        category: Category::Ocean,
        dark: true,
        colors: [0x132a2e, 0x1c4247, 0xff8a65, 0x24474c, 0x4dd0e1, 0x81c784, 0x00897b],
        look: Look { heading_family: ROUNDED, heading_caps: false, heading_style: HeadingStyle::Gradient, mark: Some(Mark::Shell), texture: Some(Texture::Hex), segment: SegmentLook::Organic, glows: Glows::None },
    },
    ThemeEntry {
        id: "seafoam",
        name: "Seafoam",
        category: Category::Ocean,
        dark: false,
        colors: [0xf0faf8, 0x0f766e, 0x14b8a6, 0xd5f0eb, 0xe76f51, 0x2a9d8f, 0x0d9488],
        look: Look { heading_family: ROUNDED, heading_caps: false, heading_style: HeadingStyle::Solid, mark: Some(Mark::Wave), texture: Some(Texture::Waves), segment: SegmentLook::Pill, glows: Glows::Top },
    },
    ThemeEntry {
        id: "coral",
        name: "Coral",
        category: Category::Ocean,
        dark: false,
        colors: [0xfff5f3, 0xc2410c, 0xff6f61, 0xffe0da, 0x006d77, 0x2a9d8f, 0xe85d4a],
        look: Look { heading_family: HUMANIST, heading_caps: false, heading_style: HeadingStyle::Solid, mark: Some(Mark::Shell), texture: Some(Texture::Bubbles), segment: SegmentLook::Organic, glows: Glows::None },
    },
    ThemeEntry {
        id: "lagoon",
        name: "Lagoon",
        category: Category::Ocean,
        dark: false,
        colors: [0xeffafc, 0x0e7490, 0x0891b2, 0xd3eef4, 0x7c3aed, 0x059669, 0x0369a1],
        look: Look { heading_family: HUMANIST, heading_caps: false, heading_style: HeadingStyle::Gradient, mark: Some(Mark::Drop), texture: Some(Texture::Waves), segment: SegmentLook::Card, glows: Glows::Both },
    },
];
