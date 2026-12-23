//! Markdown drawn as it reads on GitHub or in VS Code's preview, in the theme: `Ui::markdown_view`
//! draws the blocks `markdown_blocks` reads. Headings sized by level with room above them (a
//! line under the larger ones), paragraphs a gap apart, code blocks as one box of all their lines
//! in the code font (scrolled sideways when wider, with a Copy button), lists with their markers
//! beside their items' blocks (nested lists indented, tasks as boxes, ticked when done), quotes
//! beside a bar, tables with a header row and their columns sized to fit, rules across, and a
//! file's front matter as a small table of its fields (or not at all).
//!
//! `MarkdownStyle` sets the sizes and colours (GitHub's by default); an app draws code blocks
//! its own way (highlighted, with its own buttons) through `MarkdownHooks`. Long documents draw
//! only the blocks near sight, each kept at its height as last drawn (a screen reader still
//! hears their text), so a long file costs what's in view.

use super::found::Found;
use super::markdown::{ColumnAlign, ListItem, MarkdownBlock};
use super::rich_text::{RichResponse, RichText};
use crate::access::Role;
use crate::context::Id;
use crate::geom::{Color, Rect, vec2};
use crate::ui::{Direction, Sense, Ui};

/// How markdown is drawn: sizes are in ems of the theme's text size.
#[derive(Clone, Debug)]
pub struct MarkdownStyle {
    /// Each heading level's size, h1 to h6.
    pub heading_ems: [f32; 6],
    /// Headings to this level are in the theme's heading font (and capitals, when it has them).
    pub display_headings: u32,
    /// Headings in the text's colour, rather than the theme's strong text colour.
    pub headings_in_text_color: bool,
    /// Headings to this level have a line under them (GitHub's h1 and h2).
    pub heading_rules: u32,
    /// The space between blocks.
    pub block_gap: f32,
    /// More space above a heading than between other blocks.
    pub heading_gap: f32,
    /// The space between a tight list's items (a loose one's are `block_gap` apart).
    pub item_gap: f32,
    /// Links in the text's colour (always underlined), rather than the theme's link colour.
    pub links_in_text_color: bool,
    /// A quote's bar (the theme's separator colour when None), its background (none when None),
    /// and whether its text is the theme's weak text, as GitHub's is.
    pub quote_bar: Option<Color>,
    pub quote_bg: Option<Color>,
    pub quote_weak: bool,
    /// Inline code's background and text colours in a quote and in a table (the theme's code
    /// colours when None).
    pub quote_code: Option<(Color, Color)>,
    pub table_code: Option<(Color, Color)>,
    /// A table's header row's background and text colours (a shade of the text and the strong
    /// text colour when None).
    pub table_head: Option<(Color, Color)>,
    /// Front matter shown as a small table of its fields that have values (or left out).
    pub front_matter: bool,
    /// Each paragraph selected on its own with the keyboard too (`RichText::selectable`); without
    /// it, text is selected with the mouse across blocks, as a browser's page is.
    pub selectable: bool,
    /// Text a search found, marked on the theme's `found` tint wherever it shows: in paragraphs,
    /// headings, list items, quotes, table cells and code blocks (those drawn by `MarkdownHooks`
    /// are the hook's to mark). The blocks holding it are drawn when out of sight too, so where
    /// the first is drawn is known (`MarkdownResponse::found`).
    pub found: Option<Found>,
    /// Tasks' boxes can be clicked, or pressed with Space or Enter (`MarkdownResponse::toggled`
    /// says which, and `toggle_task` writes it into the markdown). Without it they only show
    /// whether each is done.
    pub clickable_tasks: bool,
}

impl Default for MarkdownStyle {
    /// GitHub's rendered markdown.
    fn default() -> Self {
        MarkdownStyle {
            heading_ems: [2.0, 1.5, 1.25, 1.0, 0.875, 0.85],
            display_headings: 0,
            headings_in_text_color: false,
            heading_rules: 2,
            block_gap: 1.0,
            heading_gap: 0.5,
            item_gap: 0.25,
            links_in_text_color: false,
            quote_bar: None,
            quote_bg: None,
            quote_weak: true,
            quote_code: None,
            table_code: None,
            table_head: None,
            front_matter: true,
            selectable: false,
            found: None,
            clickable_tasks: false,
        }
    }
}

/// What an app draws in markdown its own way.
pub trait MarkdownHooks {
    /// Draws a code block (`language` as its fence names it and its `title`, "" for none) and
    /// says true, or says false to have it drawn as `markdown_view` draws one.
    fn code_block(&mut self, _ui: &mut Ui, _language: &str, _title: &str, _code: &str) -> bool {
        false
    }
}

/// Every block drawn as `markdown_view` draws it.
impl MarkdownHooks for () {}

/// How far out of sight (points above and below) a document's blocks are still drawn.
const SIGHT_MARGIN: f32 = 600.0;

/// How many blocks not drawn yet are drawn out of sight each frame, to learn their heights.
const MEASURED_A_FRAME: usize = 8;

#[cfg(test)]
thread_local! {
    /// How many top-level blocks were drawn on this thread, for tests that check those out of
    /// sight aren't.
    pub(crate) static BLOCKS_DRAWN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many times a top-level block's text was made from its blocks on this thread (for a
    /// screen reader's group, its height's estimate, or a search), for tests that check it's
    /// made once and kept.
    static TEXTS_MADE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many columns' places were made in tables' rows on this thread (a cell's, or the room
    /// a row leaves for the columns it has no cells for), for tests that check a row costs what
    /// it holds.
    static COLUMNS_PLACED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// What's kept of a document's top-level blocks between frames, by each block's content
/// (`content_key`), at the width and text size they were drawn in. By content, never by where
/// the list of blocks is or how long: another document read into the same place, or a block
/// changed where it is, keeps nothing of what was there (kept by the list's address and length,
/// the heights of the blocks before stood for others until they were scrolled to).
#[derive(Default)]
struct Heights {
    width: f32,
    text_size: f32,
    blocks: std::collections::HashMap<u64, KeptBlock>,
}

/// What's kept of a block: the height it took when last drawn, its height as estimated before
/// that, and its text as a screen reader hears it while it's out of sight, each made once.
#[derive(Clone, Default)]
struct KeptBlock {
    height: Option<f32>,
    estimate: Option<f32>,
    text: Option<std::sync::Arc<str>>,
}

impl KeptBlock {
    /// `block`'s text, made the first time it's asked for.
    fn text(&mut self, block: &MarkdownBlock) -> std::sync::Arc<str> {
        self.text
            .get_or_insert_with(|| {
                #[cfg(test)]
                TEXTS_MADE.with(|n| n.set(n.get() + 1));
                block.plain_text().into()
            })
            .clone()
    }
}

/// A number for `block`'s content: what it says and how it's laid out (its kind, text, sizes,
/// fonts, weights, links and what it holds), so two blocks with the same number take the same
/// room and read the same. Read from the block each frame, one pass over its bytes with nothing
/// made or copied: what tells a block changed where it is from the one before.
fn content_key(block: &MarkdownBlock) -> u64 {
    let mut fold = Fold(0x9E37_79B9_7F4A_7C15);
    fold.block(block);
    // (Mixed once more, so nearby contents' numbers are far apart)
    let mut h = fold.0;
    h ^= h >> 33;
    h = h.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
    h ^ (h >> 33)
}

/// `content_key`'s sum as it's folded together, eight bytes at a time.
struct Fold(u64);

impl Fold {
    fn word(&mut self, w: u64) {
        self.0 = (self.0.rotate_left(26) ^ w).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }

    fn text(&mut self, text: &str) {
        let bytes = text.as_bytes();
        self.word(bytes.len() as u64);
        let (chunks, rest) = bytes.as_chunks::<8>();
        for chunk in chunks {
            self.word(u64::from_le_bytes(*chunk));
        }
        if !rest.is_empty() {
            let mut last = [0u8; 8];
            last[..rest.len()].copy_from_slice(rest);
            self.word(u64::from_le_bytes(last));
        }
    }

    fn rich(&mut self, rich: &RichText) {
        self.word(rich.spans.len() as u64 ^ (u64::from(rich.no_wrap) << 63));
        for span in &rich.spans {
            self.text(&span.text);
            let flags = [span.italic, span.underline, span.strikethrough, span.code, span.link_continued, span.link.is_some()];
            self.word(flags.iter().fold(0, |bits, on| bits << 1 | u64::from(*on)));
            self.word(span.size.map_or(u64::MAX, |size| u64::from(size.to_bits())));
            self.word(span.font.map_or(u64::MAX, |font| font.0 as u64));
            self.word(u64::from(span.weight.unwrap_or(0)) | u64::from(span.heading.unwrap_or(0)) << 16);
            self.word(u64::from(span.letter_spacing.to_bits()));
            if let Some(link) = &span.link {
                self.text(link);
            }
        }
    }

    fn blocks(&mut self, blocks: &[MarkdownBlock]) {
        self.word(blocks.len() as u64);
        for block in blocks {
            self.block(block);
        }
    }

    fn block(&mut self, block: &MarkdownBlock) {
        match block {
            MarkdownBlock::Heading { level, text } => {
                self.word(1 | u64::from(*level) << 8);
                self.rich(text);
            }
            MarkdownBlock::Text(text) => {
                self.word(2);
                self.rich(text);
            }
            MarkdownBlock::Quote(inner) => {
                self.word(3);
                self.blocks(inner);
            }
            MarkdownBlock::Alert { kind, blocks } => {
                self.word(4 | (*kind as u64) << 8);
                self.blocks(blocks);
            }
            MarkdownBlock::Table { header, align, rows } => {
                self.word(5 | (header.len() as u64) << 8);
                header.iter().for_each(|cell| self.rich(cell));
                self.word(align.len() as u64);
                align.iter().for_each(|a| self.word(*a as u64));
                self.word(rows.len() as u64);
                for row in rows {
                    self.word(row.len() as u64);
                    row.iter().for_each(|cell| self.rich(cell));
                }
            }
            MarkdownBlock::Code { language, title, code } => {
                self.word(6);
                self.text(language);
                self.text(title);
                self.text(code);
            }
            MarkdownBlock::List { start, tight, items } => {
                self.word(7 | u64::from(*tight) << 8 | u64::from(start.is_some()) << 9);
                self.word(start.unwrap_or(0));
                self.word(items.len() as u64);
                for item in items {
                    self.word(match item.task {
                        None => 0,
                        Some(false) => 1,
                        Some(true) => 2,
                    });
                    self.blocks(&item.blocks);
                }
            }
            MarkdownBlock::Rule => self.word(8),
            MarkdownBlock::FrontMatter(fields) => {
                self.word(9 | (fields.len() as u64) << 8);
                for (key, value) in fields {
                    self.text(key);
                    self.text(value);
                }
            }
        }
    }
}

/// What a markdown view did this frame (`Ui::markdown_view_response`).
#[derive(Clone, Debug, Default)]
pub struct MarkdownResponse {
    /// A link clicked in it, as written.
    pub clicked: Option<String>,
    /// Where the first place `MarkdownStyle::found` is was drawn (on screen), for the app to scroll
    /// it into sight (`Ui::scroll_to_rect`) once.
    pub found: Option<Rect>,
    /// How many places it was marked in, in the blocks drawn.
    pub found_count: usize,
    /// The task whose box was clicked (`MarkdownStyle::clickable_tasks`): its place among the
    /// document's tasks, from 0, as `task_states` lists them and `toggle_task` takes it. It's
    /// drawn as the blocks have it: the app changes the markdown.
    pub toggled: Option<usize>,
}

impl Ui<'_> {
    /// Draws markdown's `blocks` (from `markdown_blocks`) as `style` says, code blocks drawn by
    /// `hooks` when it draws them. A link clicked in it, as written. Blocks far out of sight are
    /// passed over at their height as last drawn, kept by each block's content: read `blocks`
    /// once and keep them, not every frame, since reading them is the costly part.
    pub fn markdown_view(&mut self, blocks: &[MarkdownBlock], style: &MarkdownStyle, hooks: &mut dyn MarkdownHooks) -> Option<String> {
        self.markdown_view_response(blocks, style, hooks).clicked
    }

    /// Draws markdown as `markdown_view` does, saying what it did: the link clicked, and where
    /// what `style.found` marks was drawn.
    pub fn markdown_view_response(&mut self, blocks: &[MarkdownBlock], style: &MarkdownStyle, hooks: &mut dyn MarkdownHooks) -> MarkdownResponse {
        let mut draw = Draw { style, hooks, clicked: None, lists: 0, quoted: false, code_id: 0, found: None, found_count: 0, tasks: 0, toggled: None };
        let id = self.next_id();
        // (Ids of its own: another document drawn beside it in the same place has other ones)
        self.push_id(id, |ui| draw.top(ui, id, blocks));
        MarkdownResponse { clicked: draw.clicked, found: draw.found, found_count: draw.found_count, toggled: draw.toggled }
    }

    /// Puts `text` on the clipboard, as copying selected text does (`FrameOutput::copied_text`).
    pub fn copy_text(&mut self, text: impl Into<String>) {
        self.ctx.output.copied_text = Some(text.into());
    }
}

/// Drawing a document: its style and hooks, the link clicked, and where in it the drawing is.
struct Draw<'a> {
    style: &'a MarkdownStyle,
    hooks: &'a mut dyn MarkdownHooks,
    clicked: Option<String>,
    /// How many lists deep.
    lists: usize,
    quoted: bool,
    /// Code blocks drawn so far, for their ids.
    code_id: usize,
    /// Where the first place found was drawn, and how many were.
    found: Option<Rect>,
    found_count: usize,
    /// Tasks so far, drawn or passed over, and the one clicked.
    tasks: usize,
    toggled: Option<usize>,
}

impl Draw<'_> {
    /// The document's blocks, those far out of sight passed over at their height as last drawn
    /// (or as estimated, for a few a frame), with a group naming their text in their place.
    fn top(&mut self, ui: &mut Ui, id: Id, blocks: &[MarkdownBlock]) {
        let mut seen: Heights = ui.ctx.take_state(id);
        let width = ui.available_width();
        let text_size = ui.theme().text_size;
        if (seen.width - width).abs() > 0.5 || seen.text_size != text_size {
            seen = Heights { width, text_size, blocks: Default::default() };
        }
        // What's kept of the blocks there are now: that of blocks gone goes with them
        let mut kept_now: std::collections::HashMap<u64, KeptBlock> = std::collections::HashMap::with_capacity(blocks.len());
        let clip = ui.clip_rect();
        let spacing = ui.theme().item_spacing.y;
        let mut measured = 0;
        for (k, block) in blocks.iter().enumerate() {
            if k > 0 {
                self.gap(ui, block, self.style.block_gap);
            }
            let start = ui.cursor();
            // (Blocks alike share what's kept: they take the same room and read the same)
            let key = content_key(block);
            let mut kept = kept_now.get(&key).cloned().or_else(|| seen.blocks.remove(&key)).unwrap_or_default();
            let known = kept.height;
            let height = match (known, kept.estimate) {
                (Some(h), _) | (None, Some(h)) => h,
                (None, None) => {
                    let text = kept.text(block);
                    *kept.estimate.insert(estimate(block, &text, text_size, width))
                }
            };
            let away = start.y > clip.max.y + SIGHT_MARGIN || start.y + height < clip.min.y - SIGHT_MARGIN;
            // (One holding what was found is drawn, so where it is is known)
            let holds_found = self.style.found.as_ref().is_some_and(|f| !f.ranges_in(&kept.text(block)).is_empty());
            if away && !holds_found && (known.is_some() || measured >= MEASURED_A_FRAME) {
                let rect = Rect::from_min_size(start, vec2(width, (height - spacing).max(0.0)));
                ui.reserve(rect);
                ui.access_node(id.with(("block", k)), rect, Role::Group, &kept.text(block));
                if self.style.clickable_tasks {
                    self.tasks += super::markdown::task_states(std::slice::from_ref(block)).len();
                }
                kept_now.insert(key, kept);
                continue;
            }
            if away {
                measured += 1;
            }
            #[cfg(test)]
            BLOCKS_DRAWN.with(|n| n.set(n.get() + 1));
            ui.push_id(("block", k), |ui| self.block(ui, block));
            kept.height = Some(ui.cursor().y - start.y);
            kept_now.insert(key, kept);
        }
        seen.blocks = kept_now;
        *ui.ctx.state::<Heights>(id) = seen;
    }

    /// The space before `block`: `gap` ems, and more before a heading.
    fn gap(&self, ui: &mut Ui, block: &MarkdownBlock, gap: f32) {
        let theme = ui.theme();
        let extra = if matches!(block, MarkdownBlock::Heading { .. }) { self.style.heading_gap } else { 0.0 };
        let space = (theme.text_size * (gap + extra) - theme.item_spacing.y).max(0.0);
        ui.add_space(space);
    }

    /// `blocks`, `gap` ems apart.
    fn blocks(&mut self, ui: &mut Ui, blocks: &[MarkdownBlock], gap: f32) {
        for (k, block) in blocks.iter().enumerate() {
            if k > 0 {
                self.gap(ui, block, gap);
            }
            ui.push_id(("inner", k), |ui| self.block(ui, block));
        }
    }

    fn block(&mut self, ui: &mut Ui, block: &MarkdownBlock) {
        match block {
            MarkdownBlock::Heading { level, text } => self.heading(ui, *level, text),
            MarkdownBlock::Text(text) => {
                let code = if self.quoted { self.style.quote_code } else { None };
                self.text(ui, text, code);
            }
            MarkdownBlock::Quote(inner) => self.quote(ui, inner),
            MarkdownBlock::Alert { kind, blocks } => self.alert(ui, *kind, blocks),
            MarkdownBlock::Table { header, align, rows } => self.table(ui, header, align, rows),
            MarkdownBlock::Code { language, title, code } => {
                self.code_id += 1;
                ui.push_id(("code", self.code_id), |ui| {
                    if !self.hooks.code_block(ui, language, title, code) {
                        let r = code_box(ui, code, self.style.found.as_ref());
                        self.saw(&r);
                    }
                });
            }
            MarkdownBlock::List { start, tight, items } => self.list(ui, *start, *tight, items),
            MarkdownBlock::Rule => {
                let w = ui.available_width();
                let rect = ui.allocate(vec2(w, 2.0));
                let color = ui.theme().separator;
                ui.paint_rect(rect, color, 1.0);
            }
            MarkdownBlock::FrontMatter(fields) => {
                if self.style.front_matter {
                    front_matter(ui, fields);
                }
            }
        }
    }

    /// Notes what a label drew of what was found.
    fn saw(&mut self, r: &RichResponse) {
        if let Some(rect) = r.found {
            self.found.get_or_insert(rect);
            self.found_count += 1;
        }
    }

    /// Draws `rich`, noting a link clicked and what it drew of what was found.
    fn label(&mut self, ui: &mut Ui, rich: &RichText) {
        let r = ui.rich_label(rich);
        self.saw(&r);
        if let Some(url) = r.clicked_link {
            self.clicked = Some(url);
        }
    }

    /// `rich` with its links in the text's colour (as the style says), its code on `code`'s
    /// colours, selectable as the style says, and what was found marked.
    fn styled(&self, ui: &Ui, rich: &RichText, code: Option<(Color, Color)>) -> RichText {
        let theme = ui.theme();
        let mut rich = self.style.found.as_ref().and_then(|f| rich.marked(f)).unwrap_or_else(|| rich.clone());
        rich.selectable = self.style.selectable;
        for span in &mut rich.spans {
            if span.code {
                if let Some((bg, ink)) = code {
                    span.background = span.background.or(Some(bg));
                    span.color = span.color.or(Some(ink));
                }
            } else if span.link.is_some() {
                span.underline = true;
                if self.style.links_in_text_color {
                    span.color = span.color.or(Some(theme.text));
                }
            } else if self.quoted && self.style.quote_weak {
                span.color = span.color.or(Some(theme.weak_text));
            }
        }
        rich
    }

    fn text(&mut self, ui: &mut Ui, rich: &RichText, code: Option<(Color, Color)>) {
        let rich = self.styled(ui, rich, code);
        self.label(ui, &rich);
    }

    /// A heading: bold, its level's size, in the heading font to `display_headings`, and a line
    /// under it to `heading_rules`.
    fn heading(&mut self, ui: &mut Ui, level: u32, text: &RichText) {
        let theme = ui.theme().clone();
        let level = level.clamp(1, 6);
        let size = theme.text_size * self.style.heading_ems[(level - 1) as usize];
        let display = level <= self.style.display_headings;
        let mut rich = self.styled(ui, text, None);
        for span in &mut rich.spans {
            span.size = Some(span.size.unwrap_or(size));
            span.weight = Some(span.weight.unwrap_or(700));
            if display && !span.code {
                span.font = span.font.or(theme.heading_font);
                if theme.heading_caps {
                    span.text = span.text.to_uppercase();
                }
                span.letter_spacing = theme.heading_spacing;
            }
            if self.style.headings_in_text_color && span.link.is_none() {
                span.color = span.color.or(Some(theme.text));
            }
        }
        self.label(ui, &rich);
        if level <= self.style.heading_rules {
            ui.add_space((theme.text_size * 0.3 - theme.item_spacing.y).max(0.0));
            let w = ui.available_width();
            let rect = ui.allocate(vec2(w, 1.0));
            ui.paint_rect(rect, theme.separator, 0.0);
        }
    }

    /// A quote: a bar down its left, its blocks beside it.
    fn quote(&mut self, ui: &mut Ui, inner: &[MarkdownBlock]) {
        let theme = ui.theme().clone();
        let bar = self.style.quote_bar.unwrap_or(theme.separator);
        let bg = self.style.quote_bg.unwrap_or(Color::TRANSPARENT);
        let pad = theme.text_size * 0.5;
        let bar_w = (theme.text_size * 0.25).round().max(3.0);
        let was = std::mem::replace(&mut self.quoted, true);
        let (_, frame) = ui.frame(bg, pad, |ui| {
            ui.horizontal(|ui| {
                ui.add_space(bar_w + pad * 0.5);
                let w = ui.available_width();
                ui.vertical_sized(w, |ui| self.blocks(ui, inner, self.style.block_gap));
            });
        });
        self.quoted = was;
        ui.paint_rect(Rect::from_min_size(frame.min, vec2(bar_w, frame.height())), bar, 0.0);
    }

    /// A GitHub alert: as a quote, its bar in the kind's colour over a tint of it, its title
    /// first (in the text's own colour, which reads on it).
    fn alert(&mut self, ui: &mut Ui, kind: super::markdown::AlertKind, inner: &[MarkdownBlock]) {
        let theme = ui.theme().clone();
        let color = theme.named_color(kind.color_name()).unwrap_or(theme.accent);
        let pad = theme.text_size * 0.5;
        let bar_w = (theme.text_size * 0.25).round().max(3.0);
        let was = std::mem::replace(&mut self.quoted, true);
        let (_, frame) = ui.frame(color.alpha(0.12), pad, |ui| {
            ui.horizontal(|ui| {
                ui.add_space(bar_w + pad * 0.5);
                let w = ui.available_width();
                ui.vertical_sized(w, |ui| {
                    ui.rich_label(&crate::RichText::new().bold(kind.title()));
                    self.blocks(ui, inner, self.style.block_gap);
                });
            });
        });
        self.quoted = was;
        ui.paint_rect(Rect::from_min_size(frame.min, vec2(bar_w, frame.height())), color, 0.0);
    }

    /// A list: each item's marker (a bullet by its depth, a number, or a task's box) in a column
    /// beside its blocks.
    fn list(&mut self, ui: &mut Ui, start: Option<u64>, tight: bool, items: &[ListItem]) {
        let theme = ui.theme().clone();
        let ts = theme.text_size;
        let markers: Vec<String> = (0..items.len()).map(|k| match start {
            Some(n) => format!("{}.", n.saturating_add(k as u64)),
            None => ["\u{2022}", "\u{25e6}", "\u{25aa}"][self.lists % 3].to_string(),
        }).collect();
        let galleys: Vec<_> = markers.iter().map(|m| ui.layout_text(m, ts, None)).collect();
        let widest = galleys.iter().map(|g| g.size.x).fold(0.0, f32::max);
        let gutter = (widest + ts * 0.6).max(ts * 1.5);
        let gap = if tight { self.style.item_gap } else { self.style.block_gap };
        self.lists += 1;
        for (k, item) in items.iter().enumerate() {
            if k > 0 {
                ui.add_space((ts * gap - theme.item_spacing.y).max(0.0));
            }
            // (Numbered before the tasks its own blocks hold)
            let number = self.tasks;
            self.tasks += usize::from(item.task.is_some());
            ui.push_id(("item", k), |ui| {
                let top = ui.cursor();
                ui.horizontal(|ui| {
                    ui.add_space(gutter);
                    let w = ui.available_width();
                    ui.vertical_sized(w, |ui| self.blocks(ui, &item.blocks, gap));
                });
                let line = galleys[k].size.y;
                match item.task {
                    // A task's box, ticked when it's done, named for a screen reader as a box
                    // ticked or not
                    Some(done) => {
                        let side = (ts * 0.95).round();
                        let rect = Rect::from_min_size(vec2(top.x + gutter - side - ts * 0.45, top.y + (line - side) / 2.0), vec2(side, side));
                        let id = ui.make_id(("task", k));
                        // (A little more than the box takes the click: it's small)
                        let r = self.style.clickable_tasks.then(|| ui.interact(rect.expand(ts * 0.2), id, Sense::CLICK));
                        if let Some(r) = &r {
                            if r.hovered && r.enabled {
                                ui.paint_rect(rect, theme.field_bg_hovered, theme.radius.min(side * 0.25));
                                ui.set_cursor_icon(crate::CursorIcon::PointingHand);
                            }
                            if r.clicked() {
                                self.toggled = Some(number);
                            }
                        }
                        if done {
                            ui.paint_rect(rect, theme.accent, theme.radius.min(side * 0.25));
                            super::tile_select::paint_check(ui, rect, Color::WHITE);
                        } else {
                            ui.paint_stroke(rect, theme.weak_text, theme.radius.min(side * 0.25), 1.5);
                        }
                        let label = item.blocks.first().map(MarkdownBlock::plain_text).unwrap_or_default();
                        let node = match &r {
                            Some(r) => ui.access(r, Role::CheckBox, &label),
                            None => ui.access_node(id, rect, Role::CheckBox, &label),
                        };
                        node.toggled = Some(done.into());
                        node.read_only = r.is_none();
                    }
                    None => {
                        let g = &galleys[k];
                        let color = if start.is_some() { theme.text } else { theme.weak_text };
                        ui.paint_galley(vec2(top.x + gutter - g.size.x - ts * 0.45, top.y), g, color);
                    }
                }
            });
        }
        self.lists -= 1;
    }

    /// A table: its header row in its colours, bold; every row padded with a line under it,
    /// every other one faintly shaded; each column as wide as its widest cell, its cells aligned
    /// as the line under the header says. When the table is wider than the room, only the
    /// columns wider than an even share of what's left are narrowed, their text wrapping: a short
    /// column (a number, a date) keeps its width beside a column of long sentences.
    fn table(&mut self, ui: &mut Ui, header: &[RichText], align: &[ColumnAlign], rows: &[Vec<RichText>]) {
        let theme = ui.theme().clone();
        let (pad_x, pad_y) = (theme.text_size * 0.375, theme.text_size * 0.2);
        let cols = header.len().max(rows.iter().map(Vec::len).max().unwrap_or(0)).max(1);
        let spacing = theme.item_spacing.x;
        let (head_bg, head_ink) = self.style.table_head.unwrap_or((theme.text.alpha(0.08), theme.strong_text));
        let code = self.style.table_code;
        // Each cell as it's drawn (the header's bold), and how wide it is on one line
        let cells: Vec<Vec<(RichText, f32)>> = std::iter::once(header)
            .chain(rows.iter().map(Vec::as_slice))
            .enumerate()
            .map(|(r, row)| {
                row.iter()
                    .map(|cell| {
                        let mut rich = self.styled(ui, cell, code);
                        if r == 0 {
                            for span in rich.spans.iter_mut().filter(|s| !s.code) {
                                span.color = Some(head_ink);
                                span.weight = Some(span.weight.unwrap_or(700));
                            }
                        }
                        // (Rounded up: text exactly as wide as its room never wraps on a fraction)
                        let width = ui.rich_width(&rich).ceil() + 1.0;
                        (rich, width)
                    })
                    .collect()
            })
            .collect();
        // (Each cell looked at once: a row costs the cells it holds, not the columns there are)
        let mut natural = vec![0.0f32; cols];
        for row in &cells {
            for (c, (_, w)) in row.iter().enumerate() {
                natural[c] = natural[c].max(*w);
            }
        }
        // The room for the cells' text: the padding and the gaps between columns taken first
        let room = (ui.available_width() - spacing * (cols - 1) as f32 - pad_x * 2.0 * cols as f32).max(cols as f32 * MIN_COLUMN);
        let widths: Vec<f32> = fit_columns(&natural, room).into_iter().map(|w| w + pad_x * 2.0).collect();
        let table_w: f32 = widths.iter().sum::<f32>() + spacing * (cols - 1) as f32;
        // Where each column ends, from the table's left: the room a short row leaves for the
        // columns it has no cells for is kept in one piece, not a place made for each
        let mut ends = Vec::with_capacity(cols);
        let mut end = 0.0;
        for (c, width) in widths.iter().enumerate() {
            end += width + if c > 0 { spacing } else { 0.0 };
            ends.push(end);
        }
        let item_y = theme.item_spacing.y;
        let mut whole: Option<Rect> = None;
        for (r, row) in cells.iter().enumerate() {
            let bg = match r {
                0 => head_bg,
                r if r % 2 == 0 => theme.text.alpha(0.04),
                _ => Color::TRANSPARENT,
            };
            let (_, rect) = ui.push_id(("row", r), |ui| {
                ui.vertical_sized(table_w, |ui| {
                    ui.frame(bg, 0.0, |ui| {
                        ui.horizontal(|ui| {
                            for (c, ((rich, natural), width)) in row.iter().zip(&widths).enumerate() {
                                #[cfg(test)]
                                COLUMNS_PLACED.with(|n| n.set(n.get() + 1));
                                ui.vertical_sized(*width, |ui| {
                                    // (The column's whole width, whatever its cell holds)
                                    ui.allocate(vec2(*width, 0.0));
                                    ui.add_space(pad_y - item_y);
                                    let inner = width - pad_x * 2.0;
                                    let shown = natural.min(inner);
                                    let lead = match align.get(c).copied().unwrap_or_default() {
                                        ColumnAlign::Center => ((inner - shown) / 2.0).max(0.0),
                                        ColumnAlign::Right => (inner - shown).max(0.0),
                                        _ => 0.0,
                                    };
                                    ui.horizontal(|ui| {
                                        ui.add_space(pad_x + lead);
                                        ui.vertical_sized(inner - lead, |ui| self.label(ui, rich));
                                    });
                                    ui.add_space(pad_y - item_y);
                                });
                            }
                            // The columns after the row's last cell: their room, as empty cells take
                            let held = row.len().min(cols);
                            let rest = table_w - held.checked_sub(1).map_or(0.0, |last| ends[last] + spacing);
                            if held < cols && rest > 0.0 {
                                #[cfg(test)]
                                COLUMNS_PLACED.with(|n| n.set(n.get() + 1));
                                ui.vertical_sized(rest, |ui| {
                                    ui.allocate(vec2(rest, 0.0));
                                    ui.add_space(pad_y - item_y);
                                });
                            }
                        });
                    })
                })
            });
            // (A line under each row)
            ui.paint_rect(Rect::from_min_size(vec2(rect.min.x, rect.max.y - 1.0), vec2(rect.width(), 1.0)), theme.separator, 0.0);
            whole = Some(whole.map_or(rect, |w| w.union(&rect)));
            ui.add_space(-item_y);
        }
        // (A line between the columns, down all the rows at once, and one round the whole table)
        if let Some(whole) = whole {
            for end in ends.iter().take(cols - 1) {
                let x = whole.min.x + end + spacing / 2.0;
                ui.paint_rect(Rect::from_min_max(vec2(x - 0.5, whole.min.y), vec2(x + 0.5, whole.max.y)), theme.separator, 0.0);
            }
            ui.paint_stroke(whole, theme.separator, 0.0, 1.0);
        }
        ui.add_space(item_y);
    }
}

/// The narrowest a table's column is made.
const MIN_COLUMN: f32 = 24.0;

/// Columns `natural` wide fitted into `room`: as they are when they fit; otherwise the narrower
/// columns keep their widths and those wider than an even share of the room they leave are
/// narrowed to that share (none narrower than `MIN_COLUMN`).
fn fit_columns(natural: &[f32], room: f32) -> Vec<f32> {
    if natural.iter().sum::<f32>() <= room {
        return natural.to_vec();
    }
    let mut order: Vec<usize> = (0..natural.len()).collect();
    order.sort_by(|a, b| natural[*a].total_cmp(&natural[*b]));
    let mut widths = natural.to_vec();
    let mut left = room;
    for (done, &c) in order.iter().enumerate() {
        let share = left / (natural.len() - done) as f32;
        widths[c] = natural[c].min(share).max(MIN_COLUMN);
        left -= widths[c];
    }
    widths
}

/// About how tall `block`, whose text is `text`, draws `width` wide, before it has been.
fn estimate(block: &MarkdownBlock, text: &str, text_size: f32, width: f32) -> f32 {
    let per_line = (width / (text_size * 0.5)).max(10.0);
    let lines: f32 = text.split('\n').map(|l| (l.chars().count() as f32 / per_line).ceil().max(1.0)).sum();
    let size = match block {
        MarkdownBlock::Heading { level, .. } => text_size * (2.2 - *level as f32 * 0.2).max(1.0),
        _ => text_size,
    };
    lines * size * 1.45 + if matches!(block, MarkdownBlock::Code { .. } | MarkdownBlock::Table { .. } | MarkdownBlock::Quote(_) | MarkdownBlock::Alert { .. }) { text_size * 2.0 } else { 0.0 }
}

/// A code block as `markdown_view` draws one: a rounded box on the theme's code background, all
/// its lines one text in the code font (selected and read as one), scrolled sideways when wider
/// than the box, and a Copy button at its top right; what was `found` in it marked.
fn code_box(ui: &mut Ui, code: &str, found: Option<&Found>) -> RichResponse {
    let theme = ui.theme().clone();
    let pad = theme.text_size * 0.75;
    let font = theme.code_font;
    let text = if code.is_empty() { " " } else { code };
    let rich = RichText::new().text(text).font(font).color(theme.code.text).no_wrap();
    let rich = found.and_then(|f| rich.marked(f)).unwrap_or(rich);
    // (Its width from its longest line in the monospaced font, not laid out each frame)
    let advance = ui.layout_text_in("M", font, theme.text_size, None).size.x;
    let longest = code.split('\n').map(|l| l.chars().map(|c| if c == '\t' { 4 } else { 1 }).sum::<usize>()).max().unwrap_or(0);
    let content_w = (longest + 1) as f32 * advance;
    let mut drawn = RichResponse::default();
    let (_, frame) = ui.frame(theme.code.bg, pad, |ui| {
        ui.side_scroll_area("code", content_w, |ui| {
            drawn = ui.rich_label(&rich);
        });
    });
    // Copy, over its top right corner
    let label = "Copy";
    let g = ui.layout_text(label, theme.small_text_size, None);
    let size = vec2(g.size.x + theme.button_padding.x * 2.0, g.size.y + theme.button_padding.y);
    let at = Rect::from_min_size(vec2(frame.max.x - size.x - pad * 0.5, frame.min.y + pad * 0.5), size);
    let mut corner = ui.child_ui(at, Direction::Horizontal { wrap: false });
    if corner.small_button(label).clicked() {
        drop(corner);
        ui.copy_text(code);
    }
    drawn
}

/// Front matter as a small table: each field with a value, its name in the weak text colour.
fn front_matter(ui: &mut Ui, fields: &[(String, String)]) {
    let shown: Vec<&(String, String)> = fields.iter().filter(|(_, v)| !v.trim().is_empty()).collect();
    if shown.is_empty() {
        return;
    }
    let theme = ui.theme().clone();
    let key_w = shown.iter().map(|(k, _)| ui.layout_text(k, theme.small_text_size, None).size.x).fold(0.0, f32::max) + theme.text_size;
    ui.frame(theme.text.alpha(0.04), theme.text_size * 0.5, |ui| {
        for (k, (key, value)) in shown.iter().enumerate() {
            ui.push_id(("field", k), |ui| {
                ui.horizontal(|ui| {
                    ui.vertical_sized(key_w, |ui| {
                        ui.rich_label(&RichText::new().text(key.as_str()).size(theme.small_text_size).color(theme.weak_text));
                    });
                    let w = ui.available_width();
                    ui.vertical_sized(w, |ui| {
                        ui.rich_label(&RichText::new().text(value.as_str()).size(theme.small_text_size));
                    });
                });
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::Harness;
    use crate::widgets::{LineBreaks, MarkdownOptions, markdown_blocks};

    fn read(md: &str) -> Vec<MarkdownBlock> {
        markdown_blocks(md, &MarkdownOptions { front_matter: true, line_breaks: LineBreaks::Joined, ..Default::default() })
    }

    /// A code block is one box holding all its lines as one text (not a strip of inline code a
    /// line), with Copy putting them on the clipboard; front matter with values shows as a
    /// table, empty fields and comments not at all; a task is a box ticked or not; headings
    /// are headings (2026-12-07: a README's code was a strip of inline code a line, and a page's
    /// front matter a heading).
    #[test]
    fn code_is_one_block_tasks_are_boxes_and_front_matter_is_a_table() {
        let blocks = read("---\ntitle: \"Guide\"\nsubtitle: \"\"\n---\n\n# Setup\n\n<!-- segment -->\n\n```rust\nfn main() {}\n\nlet x = 1;\n```\n\n- [x] Built\n- [ ] Shipped\n  - nested\n");
        let mut h = Harness::new(move |ui| {
            ui.markdown_view(&blocks, &MarkdownStyle::default(), &mut ());
        });
        h.step();
        let tree = h.tree().dump();
        assert!(h.query(Role::Paragraph, "fn main() {}\n\nlet x = 1;").is_some(), "{tree}");
        assert!(!tree.contains("segment"), "{tree}");
        assert!(tree.contains("Guide") && !tree.contains("subtitle"), "{tree}");
        assert!(h.query(Role::Heading, "Setup").is_some(), "{tree}");
        let built = h.query(Role::CheckBox, "Built").expect("a task's box");
        assert_eq!(built.toggled, Some(true.into()));
        assert_eq!(h.query(Role::CheckBox, "Shipped").unwrap().toggled, Some(false.into()));
        assert!(h.query(Role::Paragraph, "nested").is_some(), "{tree}");
        h.click(Role::Button, "Copy").step();
        assert_eq!(h.take_copied().as_deref(), Some("fn main() {}\n\nlet x = 1;"));
    }

    /// Tasks' boxes are clicked, or pressed with the keyboard, when the style says so, each said by
    /// its place among the document's tasks: nested ones and those out of sight counted. Without
    /// it a click does nothing.
    #[test]
    fn a_tasks_box_is_clicked_and_says_which_it_is() {
        let long = (0..200).map(|n| format!("Paragraph {n}.\n\n")).collect::<String>();
        let text = format!("- [x] Built\n- [ ] Shipped\n  1. [ ] Nested\n- [ ] After\n\n{long}> - [ ] Quoted\n");
        for clickable in [true, false] {
            let blocks = read(&text);
            let style = MarkdownStyle { clickable_tasks: clickable, ..MarkdownStyle::default() };
            let mut h = Harness::new_state(
                move |ui, seen: &mut Vec<usize>| {
                    ui.scroll_area("page", 300.0, |ui| seen.extend(ui.markdown_view_response(&blocks, &style, &mut ()).toggled));
                },
                Vec::new(),
            );
            h.step();
            for name in ["Built", "Nested", "After"] {
                assert_eq!(h.query(Role::CheckBox, name).unwrap().read_only, !clickable);
                let at = h.query(Role::CheckBox, name).unwrap().rect.center();
                h.click_at(at);
                h.step();
            }
            assert_eq!(*h.state(), if clickable { vec![0, 2, 3] } else { vec![] });
            if clickable {
                h.focus(Role::CheckBox, "After").press(crate::Key::Space);
                h.step();
                assert_eq!(*h.state(), vec![0, 2, 3, 3], "Space presses the one with the focus");
            }
        }
        // Tasks passed over out of sight are counted
        let blocks = read(&format!("- [ ] First\n\n{long}- [ ] Last\n"));
        let style = MarkdownStyle { clickable_tasks: true, ..MarkdownStyle::default() };
        let mut h = Harness::new_state(
            move |ui, seen: &mut Vec<usize>| {
                ui.scroll_area("page", 300.0, |ui| {
                    let r = ui.markdown_view_response(&blocks, &style, &mut ());
                    seen.extend(r.toggled);
                });
            },
            Vec::new(),
        );
        for _ in 0..60 {
            h.step();
        }
        for _ in 0..200 {
            h.scroll_at(vec2(50.0, 100.0), vec2(0.0, -400.0));
            h.step();
        }
        assert!(h.query(Role::CheckBox, "First").is_none(), "it's far out of sight");
        let at = h.query(Role::CheckBox, "Last").unwrap().rect.center();
        h.click_at(at);
        h.step();
        assert_eq!(*h.state(), vec![1]);
    }

    /// Two documents drawn one after the other each keep their own ids, so both are heard and a
    /// click goes to the box it's on (2026-12-22: the second's took the place of the first's).
    #[test]
    fn documents_side_by_side_have_ids_of_their_own() {
        let docs = [read("- [ ] First\n"), read("- [ ] Second\n")];
        let style = MarkdownStyle { clickable_tasks: true, ..MarkdownStyle::default() };
        let mut h = Harness::new_state(
            move |ui, seen: &mut Vec<usize>| {
                for (at, blocks) in docs.iter().enumerate() {
                    if ui.markdown_view_response(blocks, &style, &mut ()).toggled.is_some() {
                        seen.push(at);
                    }
                }
            },
            Vec::new(),
        );
        h.step();
        h.click(Role::CheckBox, "First").step();
        h.click(Role::CheckBox, "Second").step();
        assert_eq!(*h.state(), vec![0, 1]);
    }

    /// A table wider than the room narrows only its columns wider than their share: a short
    /// column (a time, a bold header word) stays on one line beside a column of long sentences,
    /// which wraps (2026-12-10: every column was narrowed alike, so "585 ms" and "Benchmark"
    /// broke onto two lines).
    #[test]
    fn a_wide_table_wraps_its_long_column_and_keeps_short_ones_on_one_line() {
        let long = "Starting the shell and running one line: the cost every script and page block pays first, and then some more words to make it wrap.";
        let blocks = read(&format!("| Benchmark | What it measures | pwsh | Ran |\n|---|---|--:|---|\n| Startup | {long} | 585 ms | 2026-12-10 07:43 |\n"));
        let mut h = Harness::new(move |ui| {
            ui.markdown_view(&blocks, &MarkdownStyle::default(), &mut ());
        });
        h.set_size(vec2(520.0, 800.0)).step();
        let tree = h.tree().dump();
        let line = h.query(Role::Paragraph, "Startup").unwrap_or_else(|| panic!("{tree}")).rect.height();
        for short in ["Benchmark", "585 ms", "2026-12-10 07:43", "pwsh"] {
            let cell = h.query(Role::Paragraph, short).unwrap_or_else(|| panic!("{short}: {tree}"));
            assert!(cell.rect.height() < line * 1.5, "{short} is on one line: {} against {line}", cell.rect.height());
        }
        let wrapped = h.query(Role::Paragraph, long).unwrap_or_else(|| panic!("{tree}"));
        assert!(wrapped.rect.height() > line * 1.5, "the long column wraps");
        assert!(wrapped.rect.max.x <= 520.0, "and the table fits: {:?}", wrapped.rect);
    }

    /// A table's row costs the cells it holds, not the columns the table has: rows shorter than
    /// the header keep the room of the columns they lack in one piece, and still lie under the
    /// header's columns (a header of thousands of columns over thousands of rows of one cell,
    /// a few kilobytes of markdown, placed a column for each of each row every frame, and the
    /// window stopped answering).
    #[test]
    fn a_tables_short_rows_cost_their_own_cells_not_every_column() {
        let n = 60;
        let md = format!("{}\n{}\n{}", "a|".repeat(n), "-|".repeat(n), "| b |\n".repeat(n));
        let blocks = read(&md);
        let MarkdownBlock::Table { header, rows, .. } = &blocks[0] else { panic!("{:?}", blocks[0]) };
        assert_eq!((header.len(), rows.len(), rows[0].len()), (n, n, 1));
        let mut h = Harness::new(move |ui| {
            ui.markdown_view(&blocks, &MarkdownStyle::default(), &mut ());
        });
        h.set_size(vec2(4000.0, 4000.0)).step();
        COLUMNS_PLACED.with(|c| c.set(0));
        h.step();
        let placed = COLUMNS_PLACED.with(|c| c.get());
        assert!(placed <= 3 * n, "{placed} columns placed for {n} header cells and {n} rows of one cell");
        // Every cell is still there, each row's under the header's first column
        let (heads, cells) = (h.all(Role::Paragraph).into_iter().filter(|p| p.label == "a").collect::<Vec<_>>(), h.all(Role::Paragraph).into_iter().filter(|p| p.label == "b").collect::<Vec<_>>());
        assert_eq!((heads.len(), cells.len()), (n, n));
        assert!(cells.iter().all(|c| c.rect.min.x == heads[0].rect.min.x), "the rows' cells are in the first column");
        assert!(cells.windows(2).all(|w| w[1].rect.min.y > w[0].rect.min.y), "a row under the one before");
    }

    /// A block out of sight keeps the text a screen reader hears of it, made once: a frame
    /// drawing the document unchanged makes no block's text again (each frame joined every
    /// out-of-sight block's text anew, a long file's whole text every frame), and it's still
    /// what's heard.
    #[test]
    fn out_of_sight_blocks_keep_their_text_made_once() {
        let md: String = (0..400).map(|k| format!("Paragraph number {k} of many.\n\n")).collect();
        let blocks = read(&md);
        let mut h = Harness::new(move |ui| {
            ui.scroll_area("doc", 400.0, |ui| {
                ui.markdown_view(&blocks, &MarkdownStyle::default(), &mut ());
            });
        });
        h.steps(2);
        TEXTS_MADE.with(|n| n.set(0));
        h.steps(3);
        assert_eq!(TEXTS_MADE.with(|n| n.get()), 0, "kept, not made again");
        let tree = h.tree().dump();
        assert!(tree.contains("Paragraph number 399 of many.") && tree.contains("Paragraph number 200 of many."), "out of sight, still read");
    }

    /// What's kept of a block (its height, its text) is kept for that block's content: another
    /// block put where it was, the list in the same place and as long, is measured afresh and
    /// read as itself (kept by where the list is and how long, the block before's height stood
    /// for it until it was scrolled to: a gap, or text over text).
    #[test]
    fn a_block_changed_where_it_is_keeps_nothing_of_the_one_before() {
        let md: String = (0..400).map(|k| format!("Paragraph number {k} of many.\n\n")).collect();
        let mut h = Harness::new_state(
            |ui, blocks: &mut Vec<MarkdownBlock>| {
                ui.scroll_area("doc", 400.0, |ui| {
                    ui.markdown_view(blocks, &MarkdownStyle::default(), &mut ());
                });
            },
            read(&md),
        );
        // (Every block measured: a few out of sight each frame)
        h.steps(60);
        BLOCKS_DRAWN.with(|n| n.set(0));
        h.step();
        let steady = BLOCKS_DRAWN.with(|n| n.get());
        assert!(steady < 120, "{steady} of 400 drawn");
        let place = h.state().as_ptr();
        h.state_mut()[300] = read(&"Another paragraph, long enough to take many rows where it's drawn. ".repeat(40)).remove(0);
        assert_eq!((h.state().as_ptr(), h.state().len()), (place, 400), "the same list, as long");
        BLOCKS_DRAWN.with(|n| n.set(0));
        h.step();
        assert_eq!(BLOCKS_DRAWN.with(|n| n.get()), steady + 1, "the new block is measured");
        assert!(h.tree().dump().contains("Another paragraph, long enough"), "and read as itself");
        // The others keep theirs
        BLOCKS_DRAWN.with(|n| n.set(0));
        h.step();
        assert_eq!(BLOCKS_DRAWN.with(|n| n.get()), steady);
    }

    /// Columns that fit keep their widths; otherwise those narrower than an even share keep
    /// theirs and the rest share what's left.
    #[test]
    fn columns_are_fitted_by_narrowing_only_the_wide_ones() {
        assert_eq!(fit_columns(&[50.0, 100.0], 200.0), [50.0, 100.0]);
        assert_eq!(fit_columns(&[50.0, 600.0, 60.0], 410.0), [50.0, 300.0, 60.0]);
        assert_eq!(fit_columns(&[300.0, 500.0, 40.0], 340.0), [150.0, 150.0, 40.0]);
        assert_eq!(fit_columns(&[100.0, 100.0], 10.0), [MIN_COLUMN, MIN_COLUMN]);
    }

    /// GitHub's alerts: a quote whose first line is `[!WARNING]` (any case) is an alert of that
    /// kind, its title shown and its marker never; another quote is a quote.
    #[test]
    fn a_quote_starting_with_an_alerts_kind_is_that_alert() {
        let blocks = read("> [!warning]\n> Releases go out on **push**.\n\n> [!NOTE] not alone\n> on its line");
        let MarkdownBlock::Alert { kind, blocks: inner } = &blocks[0] else { panic!("{blocks:?}") };
        assert_eq!(*kind, crate::widgets::AlertKind::Warning);
        assert_eq!(inner[0].plain_text(), "Releases go out on push.");
        assert!(matches!(blocks[1], MarkdownBlock::Quote(_)), "{blocks:?}");
        let mut h = Harness::new(move |ui| {
            ui.markdown_view(&blocks, &MarkdownStyle::default(), &mut ());
        });
        h.step();
        let tree = h.tree().dump();
        assert!(tree.contains("Warning") && tree.contains("Releases go out on") && !tree.contains("[!warning]"), "{tree}");
    }

    /// A code block's hook draws it in the app's way, and a link clicked in a list item, a quote
    /// or a table is given back.
    #[test]
    fn hooks_draw_code_and_links_are_given_back_from_inside_blocks() {
        struct Mine(usize);
        impl MarkdownHooks for Mine {
            fn code_block(&mut self, ui: &mut Ui, language: &str, _title: &str, code: &str) -> bool {
                self.0 += 1;
                ui.label(&format!("{language}: {code}"));
                true
            }
        }
        let blocks = read("```sh\nls\n```\n\n> quoted [a](https://a.dev)\n\n| x |\n|---|\n| [b](https://b.dev) |\n\n1. [c](https://c.dev)");
        let mut h = Harness::new_state(
            move |ui, state: &mut (Vec<String>, usize)| {
                let mut hooks = Mine(0);
                if let Some(url) = ui.markdown_view(&blocks, &MarkdownStyle::default(), &mut hooks) {
                    state.0.push(url);
                }
                state.1 = hooks.0;
            },
            (Vec::new(), 0),
        );
        h.step();
        assert!(h.query(Role::Label, "sh: ls").is_some());
        assert_eq!(h.state().1, 1);
        for name in ["a", "b", "c"] {
            h.click(Role::Link, name).step();
        }
        assert_eq!(h.state().0, ["https://a.dev", "https://b.dev", "https://c.dev"]);
    }

    /// What a search found is marked in a heading, a paragraph, a list item, a table cell and a
    /// code block, in any case, and where the first is drawn is told: the heading it's in.
    #[test]
    fn what_was_found_is_marked_in_every_kind_of_block_and_the_first_is_told() {
        let blocks = read("# Rollout plan\n\nThe rollout starts.\n\n- check the ROLLOUT\n\n| step |\n|---|\n| rollout |\n\n```\nrun rollout\n```\n\nNothing here.");
        let style = MarkdownStyle { found: Some(Found::new("rollout", false)), ..Default::default() };
        let mut h = Harness::new_state(move |ui, st: &mut MarkdownResponse| *st = ui.markdown_view_response(&blocks, &style, &mut ()), MarkdownResponse::default());
        h.step();
        assert_eq!(h.state().found_count, 5);
        let first = h.state().found.expect("the first place found");
        let heading = h.get(Role::Heading, "Rollout plan").rect;
        assert!(heading.contains(first.center()), "{first:?} in {heading:?}");
        // Without anything to find, nothing is
        let blocks = read("The rollout starts.");
        let mut h = Harness::new_state(move |ui, st: &mut MarkdownResponse| *st = ui.markdown_view_response(&blocks, &MarkdownStyle::default(), &mut ()), MarkdownResponse::default());
        h.step();
        assert_eq!((h.state().found, h.state().found_count), (None, 0));
    }

    /// What was found far down a long document, out of sight, is still drawn, so where it is is
    /// known and can be scrolled to: asked until it shows (the heights of the blocks above it,
    /// estimated at first, are learnt as they come into sight), it's in sight.
    #[test]
    fn what_was_found_out_of_sight_is_told_and_scrolled_to() {
        let mut md: String = (0..400).map(|k| format!("Paragraph number {k} of many.\n\n")).collect();
        md.push_str("The rollout is here.");
        let blocks = read(&md);
        let style = MarkdownStyle { found: Some(Found::new("rollout", true)), ..Default::default() };
        let mut h = Harness::new_state(
            move |ui, st: &mut (Option<Rect>, bool)| {
                ui.scroll_area("doc", 400.0, |ui| {
                    let r = ui.markdown_view_response(&blocks, &style, &mut ());
                    st.0 = r.found;
                    st.1 = r.found.is_some_and(|f| { let c = ui.clip_rect().expand(0.5); c.contains(f.min) && c.contains(f.max) });
                    if let Some(found) = r.found.filter(|_| !st.1) {
                        ui.scroll_to_rect(found);
                    }
                });
            },
            (None, false),
        );
        h.step();
        let at_first = h.state().0.expect("told while out of sight");
        assert!(at_first.min.y > 400.0 && !h.state().1, "{at_first:?}");
        // (The blocks above are measured a few a frame, moving it down until all are)
        for _ in 0..100 {
            if h.state().1 {
                break;
            }
            h.step();
        }
        let now = h.state().0.expect("still told");
        assert!(h.state().1, "in sight: {now:?}");
    }

    /// A long document draws only the blocks near sight: the rest are passed over at their
    /// height, a few measured a frame, their text still there for a screen reader.
    #[test]
    fn a_long_document_draws_only_what_is_near_sight() {
        let md: String = (0..400).map(|k| format!("Paragraph number {k} of many.\n\n")).collect();
        let blocks = read(&md);
        let mut h = Harness::new(move |ui| {
            ui.scroll_area("doc", 400.0, |ui| {
                ui.markdown_view(&blocks, &MarkdownStyle::default(), &mut ());
            });
        });
        h.step();
        BLOCKS_DRAWN.with(|n| n.set(0));
        h.step();
        let drawn = BLOCKS_DRAWN.with(|n| n.get());
        assert!(drawn < 120, "{drawn} of 400 drawn");
        assert!(h.tree().dump().contains("Paragraph number 399 of many."), "out of sight, still read");
    }
}

