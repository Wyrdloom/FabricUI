// Writes src/themes/table.rs, Fabric UI's copy of Task Proxy's themes, from the THEMES table in Task Proxy's
// tools/themes/build-themes.mjs. Run it again whenever that table changes:
//
//     node tools/themes/generate.mjs <Task Proxy's repository>/tools/themes/build-themes.mjs
//
// The table is read as text and parsed as data, never imported or run: importing build-themes.mjs builds Task Proxy's
// CSS, and running it would run whatever the file holds. Only names and colours are copied: what each name draws is
// Fabric UI's own (src/look.rs, src/ui.wgsl), and every colour Fabric UI draws with is worked out from a theme's seven
// by Theme::from_palette in Rust, which keeps text readable.
import { readFileSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { readTables } from './tables.mjs';

const source = process.argv[2];
if (!source) {
    console.error('Usage: node tools/themes/generate.mjs <path to TaskProxyApp/tools/themes/build-themes.mjs>');
    process.exit(1);
}
const { FONTS, CAPS, THEMES } = readTables(readFileSync(source, 'utf8'), source);

// Names Fabric UI draws, in its enums' spelling. A name not listed here stops the script: add it to src/look.rs first.
const TEXTURES = ['noise', 'grid', 'blueprint', 'dots', 'halftone', 'iso', 'hatch', 'stripes', 'scan', 'waves', 'dunes', 'grain', 'topo', 'circuit', 'stars', 'bubbles', 'leaves', 'petals', 'confetti', 'rain', 'craters', 'streaks', 'tiles', 'hex', 'ruled', 'triangles'];
const MARKS = ['diamond', 'cube', 'squiggle', 'rule', 'circle', 'triangle', 'star', 'sparkle', 'leaf', 'flower', 'sprout', 'bolt', 'chip', 'marker', 'burst', 'mountain', 'bean', 'quill', 'sun', 'tile', 'moon', 'cloud', 'stormcloud', 'wave', 'feather', 'planet', 'comet', 'drop', 'shell', 'crosshair'];
const HEADINGS = ['gradient', 'glow', 'solid', 'highlight', 'shadow'];
const SEGMENTS = ['glass', 'carved', 'sketch', 'card', 'paper', 'neon', 'comic', 'organic', 'pill', 'angled', 'ruled', 'dashed'];
const CATEGORIES = ['Classic', 'Colors', 'Organic', 'Electric', 'Earth', 'Sky', 'Space', 'Ocean'];

const pascal = name => name.split('-').map(w => w[0].toUpperCase() + w.slice(1)).join('');
function known(list, name, what, theme) {
    if (!list.includes(name)) throw new Error(`${theme}: Fabric UI has no ${what} "${name}" (src/look.rs)`);
    return pascal(name);
}
/** A CSS font stack as a Rust slice of family names. */
function stack(css) {
    const families = css.split(',').map(f => f.trim().replace(/^["']|["']$/g, ''));
    return `&[${families.map(f => JSON.stringify(f)).join(', ')}]`;
}

const fontConsts = Object.entries(FONTS).map(([name, css]) => `/// The ${name} heading fonts: ${css.replace(/"/g, '')}.\nconst ${name.toUpperCase()}: &[&str] = ${stack(css)};`);
const entries = THEMES.map(([value, name, scheme, category, colors, font, texture, mark, heading, segment]) => {
    const id = value || 'task-proxy';
    if (!CATEGORIES.includes(category)) throw new Error(`${id}: no category "${category}"`);
    const hex = colors.split(' ').map(c => `0x${c.replace('#', '')}`);
    if (hex.length !== 7) throw new Error(`${id}: needs seven colours`);
    const look = font ? [
        `heading_family: ${font.toUpperCase()}`,
        `heading_caps: ${CAPS.has(font)}`,
        `heading_style: HeadingStyle::${known(HEADINGS, heading, 'heading style', id)}`,
        `mark: Some(Mark::${known(MARKS, mark, 'mark', id)})`,
        `texture: Some(Texture::${known(TEXTURES, texture, 'texture', id)})`,
        `segment: SegmentLook::${known(SEGMENTS, segment, 'segment look', id)}`,
    ] : ['heading_family: &[]', 'heading_caps: false', 'heading_style: HeadingStyle::Plain', 'mark: None', 'texture: None', 'segment: SegmentLook::Plain'];
    if (font && !FONTS[font]) throw new Error(`${id}: no font "${font}"`);
    return `    ThemeEntry {
        id: ${JSON.stringify(id)},
        name: ${JSON.stringify(name)},
        category: Category::${category},
        dark: ${scheme === 'dark'},
        colors: [${hex.join(', ')}],
        look: Look { ${look.join(', ')} },
    },`;
});

const out = `// Task Proxy's themes, written by tools/themes/generate.mjs from the THEMES table in Task Proxy's
// tools/themes/build-themes.mjs. Don't change it here: change that table and run the script again.

use super::{Category, ThemeEntry};
use crate::look::{HeadingStyle, Mark, SegmentLook, Texture};
use crate::theme::Look;

${fontConsts.join('\n')}

/// Every theme, by category, each category's three light and three dark together.
pub const ALL: [ThemeEntry; ${THEMES.length}] = [
${entries.join('\n')}
];
`;
const target = join(dirname(fileURLToPath(import.meta.url)), '..', '..', 'src', 'themes', 'table.rs');
writeFileSync(target, out);
console.log(`Wrote ${THEMES.length} themes to ${target}.`);
