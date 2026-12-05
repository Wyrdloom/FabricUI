// Task Proxy's themes, the source of src/themes/table.rs (written by generate.mjs). Each theme is a concept: its
// colours, a heading font, a texture behind the page, a mark beside section headings, a way of drawing those headings,
// and a look for page segments. Change the tables below, then run:
//
//     node tools/themes/generate.mjs
//
// The file is read as text and parsed as data by tables.mjs, never imported or run. Fonts are stacks of fonts that ship
// with Windows, macOS or Linux. (Moved here from Task Proxy's tools/themes/build-themes.mjs on 2026-12-05, when Task
// Proxy's web frontend went and this table's only use was Fabric UI's.)

/** Heading fonts, by feel. */
const FONTS = {
    rounded: '"Nunito", "Varela Round", "Arial Rounded MT Bold", "Segoe UI", system-ui, sans-serif',
    geometric: '"Futura", "Century Gothic", "Avenir Next", "Trebuchet MS", system-ui, sans-serif',
    serif: '"Palatino Linotype", "Book Antiqua", Palatino, "URW Palladio L", Georgia, serif',
    chiseled: '"Copperplate", "Copperplate Gothic Light", "Trajan Pro", "Palatino Linotype", Georgia, serif',
    hand: '"Segoe Print", "Bradley Hand", "Chalkboard SE", "Comic Neue", "Comic Sans MS", cursive',
    mono: '"Cascadia Code", "SF Mono", Menlo, Consolas, "DejaVu Sans Mono", monospace',
    tech: '"Bahnschrift", "DIN Alternate", "Roboto Condensed", "Arial Narrow", system-ui, sans-serif',
    slab: '"Rockwell", "Roboto Slab", "Clarendon", "Courier New", Georgia, serif',
    humanist: '"Optima", "Candara", "Segoe UI", "Fira Sans", system-ui, sans-serif',
    poster: '"Impact", "Haettenschweiler", "Arial Black", "Franklin Gothic Heavy", sans-serif',
    elegant: '"Didot", "Bodoni MT", "Bodoni 72", "Libre Bodoni", Georgia, serif',
};
/** Fonts drawn in capitals, spaced out. */
const CAPS = new Set(['chiseled', 'tech']);

/** An opacity written short, as 0.0585 rather than the 0.058499999999999996 multiplying can leave. */

/**
 * The themes: value, name, scheme, category, colors (background, title, primary, secondary, tertiary, active,
 * button), font, texture, mark, heading, segment, and glows (soft lights behind the page: 'top', 'bottom', 'both').
 * The default theme (an empty value) is Web UI's own look, so only its tile is listed.
 * Names are our own, never an editor palette's. Task Proxy saves the chosen theme by its value, so renaming one loses
 * that choice for those who had it (mocha, latte, rose-dawn and owl were renamed before 2026-12-05).
 */
const THEMES = [
    // Classic
    ['', 'Task Proxy', 'dark', 'Classic', '#333333 #1878af #5e0592 #0c2ec2 #7d0b77 #1f705c #1878af'],
    ['graphite', 'Graphite', 'dark', 'Classic', '#282c34 #21252b #61afef #3e4451 #c678dd #98c379 #528bff', 'hand', 'hatch', 'squiggle', 'solid', 'sketch'],
    ['charcoal', 'Charcoal', 'dark', 'Classic', '#2b2b2b #3c3f41 #4a88c7 #45494a #9876aa #6a8759 #365880', 'chiseled', 'noise', 'diamond', 'solid', 'carved'],
    ['daylight', 'Daylight', 'light', 'Classic', '#f4f5f7 #1e5fa8 #3b4fd8 #dde3ec #b4237d #0f766e #1d4ed8', 'rounded', 'dots', 'diamond', 'gradient', 'card', 'both'],
    ['porcelain', 'Porcelain', 'light', 'Classic', '#fafafa #383a42 #4078f2 #e5e5e6 #a626a4 #50a14f #0184bc', 'elegant', 'tiles', 'rule', 'solid', 'paper'],
    ['linen', 'Linen', 'light', 'Classic', '#ffffff #24292f #0969da #eaeef2 #8250df #1a7f37 #2da44e', 'serif', 'noise', 'quill', 'solid', 'paper'],
    // Colors
    ['velvet', 'Pastel Velvet', 'dark', 'Colors', '#1e1e2e #313244 #cba6f7 #45475a #f5c2e7 #a6e3a1 #89b4fa', 'rounded', 'dots', 'circle', 'gradient', 'pill', 'both'],
    ['nocturne', 'Nocturne', 'dark', 'Colors', '#282a36 #44475a #bd93f9 #3a3c4e #ff79c6 #50fa7b #8be9fd', 'geometric', 'iso', 'cube', 'gradient', 'glass', 'top'],
    ['prism', 'Prism', 'dark', 'Colors', '#1b1b29 #2d1b4e #ff6b6b #3b3b55 #ffd93d #6bcb77 #4d96ff', 'poster', 'triangles', 'triangle', 'gradient', 'angled', 'both'],
    ['meringue', 'Pastel Meringue', 'light', 'Colors', '#eff1f5 #dce0e8 #8839ef #ccd0da #ea76cb #40a02b #1e66f5', 'rounded', 'dots', 'circle', 'gradient', 'pill', 'top'],
    ['sherbet', 'Sherbet', 'light', 'Colors', '#fff7f0 #ff8c69 #e85d75 #ffe3d3 #7a5cfa #2fa36b #f97316', 'rounded', 'halftone', 'drop', 'highlight', 'pill'],
    ['confetti', 'Confetti', 'light', 'Colors', '#fbfbff #5b2a86 #e63946 #e9e7f5 #2a9d8f #f4a261 #3a86ff', 'geometric', 'confetti', 'star', 'solid', 'comic'],
    // Organic
    ['forest', 'Forest', 'dark', 'Organic', '#17201b #2f5d3a #3f7d4e #4b5d43 #a16207 #4d7c0f #15803d', 'humanist', 'leaves', 'leaf', 'solid', 'organic', 'top'],
    ['moss', 'Moss', 'dark', 'Organic', '#2d353b #3d484d #a7c080 #475258 #dbbc7f #83c092 #7fbbb3', 'humanist', 'topo', 'sprout', 'gradient', 'organic'],
    ['rosewood', 'Rosewood', 'dark', 'Organic', '#191724 #26233a #ebbcba #2a273f #c4a7e7 #9ccfd8 #31748f', 'elegant', 'petals', 'flower', 'gradient', 'glass', 'both'],
    ['sage', 'Sage', 'light', 'Organic', '#fdf6e3 #6c8a24 #8da101 #efebd4 #df69ba #35a77c #3a94c5', 'humanist', 'leaves', 'leaf', 'solid', 'organic'],
    ['blush', 'Blush', 'light', 'Organic', '#faf4ed #907aa9 #d7827e #f2e9e1 #b4637a #56949f #286983', 'elegant', 'petals', 'flower', 'solid', 'paper', 'top'],
    ['meadow', 'Meadow', 'light', 'Organic', '#f6faef #3f6212 #65a30d #e3eed3 #c2410c #0f766e #4d7c0f', 'rounded', 'hatch', 'sprout', 'solid', 'organic'],
    // Electric
    ['neon', 'Neon', 'dark', 'Electric', '#262335 #241b2f #ff7edb #34294f #36f9f6 #72f1b8 #fe4450', 'tech', 'grid', 'bolt', 'glow', 'neon', 'bottom'],
    ['cyber', 'Cyber', 'dark', 'Electric', '#0d0221 #261447 #f706cf #2e2157 #00f0ff #00ff9f #fd1d53', 'mono', 'circuit', 'chip', 'glow', 'angled', 'top'],
    ['voltage', 'Voltage', 'dark', 'Electric', '#101418 #1c2128 #f5d000 #2a3038 #00e5ff #7cff4f #ff5e00', 'poster', 'stripes', 'bolt', 'solid', 'ruled'],
    ['highlighter', 'Highlighter', 'light', 'Electric', '#fffdf0 #e6007a #0077ff #fff3b0 #9b00e8 #00a86b #ff4500', 'hand', 'ruled', 'marker', 'highlight', 'sketch'],
    ['circuit', 'Circuit', 'light', 'Electric', '#f0fff7 #00664f #00a37a #d4f5e6 #ff2e88 #0077b6 #00875f', 'mono', 'circuit', 'chip', 'solid', 'dashed'],
    ['pop-art', 'Pop Art', 'light', 'Electric', '#fffef5 #1d1d1d #ff1f5a #ffe45e #2b59c3 #00a676 #ff6f00', 'poster', 'halftone', 'burst', 'shadow', 'comic'],
    // Earth
    ['gravel', 'Gravel', 'dark', 'Earth', '#282828 #3c3836 #d79921 #504945 #b16286 #98971a #458588', 'slab', 'noise', 'mountain', 'solid', 'carved'],
    ['clay', 'Clay', 'dark', 'Earth', '#2a201b #4a2f24 #c96f3b #4a3a31 #7f9c6b #b58a3a #a4532c', 'slab', 'noise', 'tile', 'solid', 'carved', 'top'],
    ['espresso', 'Espresso', 'dark', 'Earth', '#1f1712 #3b2a20 #c8a27a #3a2c23 #8c6a9b #7a9a65 #a0703f', 'elegant', 'grain', 'bean', 'gradient', 'card'],
    ['paper', 'Paper', 'light', 'Earth', '#f6f1e7 #7a4b2a #8a4b2f #e8dfcf #44606f #2f6b4f #6b4226', 'serif', 'noise', 'quill', 'solid', 'paper'],
    ['sand', 'Sand', 'light', 'Earth', '#fbf1c7 #7c6f64 #b57614 #ebdbb2 #8f3f71 #79740e #076678', 'humanist', 'dunes', 'sun', 'solid', 'card', 'top'],
    ['terracotta', 'Terracotta', 'light', 'Earth', '#fbf3ee #9a3412 #c2410c #f3dfd3 #4d6a52 #a16207 #7c2d12', 'slab', 'tiles', 'tile', 'solid', 'carved'],
    // Sky
    ['twilight', 'Twilight', 'dark', 'Sky', '#1a1b26 #24283b #7aa2f7 #292e42 #bb9af7 #9ece6a #2ac3de', 'geometric', 'stars', 'moon', 'gradient', 'glass', 'both'],
    ['storm', 'Storm', 'dark', 'Sky', '#24283b #1f2335 #7dcfff #3b4261 #ff9e64 #73daca #3d59a1', 'tech', 'rain', 'stormcloud', 'solid', 'ruled', 'top'],
    ['aurora', 'Aurora', 'dark', 'Sky', '#2e3440 #3b4252 #88c0d0 #434c5e #b48ead #a3be8c #5e81ac', 'humanist', 'waves', 'wave', 'gradient', 'glass', 'both'],
    ['sky', 'Sky', 'light', 'Sky', '#eef5fb #0e7490 #0369a1 #d6e6f3 #7c3aed #047857 #0284c7', 'rounded', 'bubbles', 'cloud', 'solid', 'pill', 'both'],
    ['dawn', 'Dawn', 'light', 'Sky', '#fff8f2 #c2410c #e76f51 #fde8da #6d5bd0 #2a9d8f #f4a261', 'elegant', 'dunes', 'sun', 'gradient', 'card', 'top'],
    ['cirrus', 'Cirrus', 'light', 'Sky', '#f5f8fc #4c6a92 #3d7bd9 #e2e9f3 #8e5bd6 #2f9e7a #5a8fd8', 'humanist', 'waves', 'feather', 'solid', 'glass', 'top'],
    // Space
    ['midnight', 'Midnight', 'dark', 'Space', '#0f1724 #1f3a5f #2563eb #334155 #7c3aed #0d9488 #0369a1', 'geometric', 'stars', 'planet', 'gradient', 'glass', 'both'],
    ['nebula', 'Nebula', 'dark', 'Space', '#292d3e #1f2233 #c792ea #34394f #82aaff #c3e88d #f07178', 'geometric', 'stars', 'sparkle', 'gradient', 'glass', 'both'],
    ['nightjar', 'Nightjar', 'dark', 'Space', '#011627 #0b2942 #7fdbca #1d3b53 #c792ea #addb67 #82aaff', 'rounded', 'stars', 'moon', 'solid', 'card', 'top'],
    ['stardust', 'Stardust', 'light', 'Space', '#f5f3ff #4c1d95 #6d28d9 #e4defc #db2777 #059669 #4f46e5', 'geometric', 'stars', 'sparkle', 'gradient', 'card', 'both'],
    ['lunar', 'Lunar', 'light', 'Space', '#f4f5f7 #3b4252 #5e81ac #e5e9f0 #b48ead #4c8a5f #4c566a', 'tech', 'craters', 'moon', 'solid', 'carved'],
    ['comet', 'Comet', 'light', 'Space', '#f7f9fd #1e3a8a #2563eb #e0e7ff #f97316 #0d9488 #1d4ed8', 'geometric', 'streaks', 'comet', 'gradient', 'angled', 'top'],
    // Ocean
    ['deep-sea', 'Deep Sea', 'dark', 'Ocean', '#0f1e2e #123a52 #2ec4b6 #1d3447 #ff9f1c #3bceac #1f6f8b', 'humanist', 'waves', 'drop', 'gradient', 'glass', 'bottom'],
    ['abyss', 'Abyss', 'dark', 'Ocean', '#000c18 #082050 #6688cc #0b2a4a #9966b8 #22aa44 #225588', 'geometric', 'bubbles', 'drop', 'glow', 'glass', 'bottom'],
    ['reef', 'Reef', 'dark', 'Ocean', '#132a2e #1c4247 #ff8a65 #24474c #4dd0e1 #81c784 #00897b', 'rounded', 'hex', 'shell', 'gradient', 'organic'],
    ['seafoam', 'Seafoam', 'light', 'Ocean', '#f0faf8 #0f766e #14b8a6 #d5f0eb #e76f51 #2a9d8f #0d9488', 'rounded', 'waves', 'wave', 'solid', 'pill', 'top'],
    ['coral', 'Coral', 'light', 'Ocean', '#fff5f3 #c2410c #ff6f61 #ffe0da #006d77 #2a9d8f #e85d4a', 'humanist', 'bubbles', 'shell', 'solid', 'organic'],
    ['lagoon', 'Lagoon', 'light', 'Ocean', '#effafc #0e7490 #0891b2 #d3eef4 #7c3aed #059669 #0369a1', 'humanist', 'waves', 'drop', 'gradient', 'card', 'both'],
];

