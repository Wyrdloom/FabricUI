//! Markdown read into [`RichText`], for showing a README or notes as they read rather than as
//! they're written. A common subset of CommonMark and GitHub's additions:
//!
//! - **Blocks:** headings (`#` to `######`, and a line underlined with `===` or `---`),
//!   paragraphs (lines joined until a blank one), fenced code (```` ``` ```` or `~~~`) and code
//!   indented four spaces, quotes (`>`), bulleted and numbered lists (nested by indentation, with
//!   `[ ]` and `[x]` tasks), rules (`---`, `***`, `___`), and tables (rows of `|` cells; the
//!   line under the header is left out).
//! - **Inline:** `**bold**` and `__bold__`, `*italic*` and `_italic_`, `~~struck~~`, `` `code` ``,
//!   `[links](url)` and `<https://autolinks>`, images as their alt text, and `\` escapes.
//!
//! HTML is shown as the text it is. What isn't read is shown as written, so nothing is lost.
//! Links are clickable only as `MarkdownLinks` allows (web and mail links, by default): others
//! are shown as their text.
//!
//! `markdown_with_options` reads a paragraph's lines as `LineBreaks` says (joined, kept, or each
//! a paragraph), and `markdown_blocks` reads it into blocks (headings, text, quotes) for an app
//! that draws each block itself.

use super::rich_text::{RichSpan, RichText};

/// How a run of inline text is drawn.
#[derive(Clone, Copy, Default)]
struct Style {
    bold: bool,
    italic: bool,
    strike: bool,
}

impl Style {
    fn span(self, text: impl Into<String>) -> RichSpan {
        RichSpan {
            weight: self.bold.then_some(700),
            italic: self.italic,
            strikethrough: self.strike,
            ..RichSpan::new(text)
        }
    }
}

impl RichText {
    /// `text` as markdown (see the `markdown` module for what's read).
    pub fn from_markdown(text: &str) -> RichText {
        markdown(text)
    }
}

/// Which links in markdown are made clickable (`markdown_with`): a link is given to the app to
/// open (`FrameOutput::open_url`) only when its scheme is one of `schemes` (compared ignoring
/// case), and a relative one only once joined to `base`, which then must be too. Any other is
/// shown as its text. Markdown often comes from files no one checked (a README), so its links
/// are checked here, not left to whatever opens them: a `file:` link, `javascript:`, or a
/// scheme an app registered could otherwise be opened from one (2026-12-03).
#[derive(Clone, Copy, Debug)]
pub struct MarkdownLinks<'a> {
    /// Where relative links are from (the file's own address, say): None, they aren't links.
    pub base: Option<&'a str>,
    pub schemes: &'a [&'a str],
}

impl Default for MarkdownLinks<'_> {
    /// Web and mail links only, and no relative ones.
    fn default() -> Self {
        MarkdownLinks { base: None, schemes: &["https", "http", "mailto"] }
    }
}

impl MarkdownLinks<'_> {
    /// `url` as it may be opened, or None when it may not.
    pub fn resolve(&self, url: &str) -> Option<String> {
        let url = url.trim();
        let allowed = |u: &str| scheme_of(u).is_some_and(|s| self.schemes.iter().any(|a| a.eq_ignore_ascii_case(s)));
        if scheme_of(url).is_some() {
            return allowed(url).then(|| url.to_string());
        }
        let joined = join_url(self.base?.trim(), url);
        allowed(&joined).then_some(joined)
    }
}

/// `rel`, a relative address, joined to `base` as a browser joins them (RFC 3986's): a
/// network path takes the base's scheme, an absolute path its host, a query alone its path, a
/// fragment alone its query too, and a relative path goes beside the base's last segment; then
/// `.` and `..` segments are taken out (2026-12-03: a query alone dropped the base's file).
fn join_url(base: &str, rel: &str) -> String {
    // The base's parts: scheme with its `:`, `//host`, path, `?query` (its fragment never counts)
    let base = base.split('#').next().unwrap_or(base);
    let scheme_len = scheme_of(base).map_or(0, |s| s.len() + 1);
    let after = &base[scheme_len..];
    let host_len = after.strip_prefix("//").map_or(0, |h| 2 + h.find(['/', '?']).unwrap_or(h.len()));
    let (scheme, host) = (&base[..scheme_len], &after[..host_len]);
    let rest = &after[host_len..];
    let (path, query) = rest.split_at(rest.find('?').unwrap_or(rest.len()));
    if let Some(net) = rel.strip_prefix("//") {
        return format!("{scheme}//{net}");
    }
    // (Empty, or a fragment alone: the base itself, its query kept)
    if rel.is_empty() || rel.starts_with('#') {
        return format!("{scheme}{host}{path}{query}{rel}");
    }
    if rel.starts_with('?') {
        return format!("{scheme}{host}{path}{rel}");
    }
    // A path, with any query and fragment of its own after it
    let (rel_path, tail) = rel.split_at(rel.find(['?', '#']).unwrap_or(rel.len()));
    let merged = if rel_path.starts_with('/') {
        rel_path.to_string()
    } else if !host.is_empty() && path.is_empty() {
        format!("/{rel_path}")
    } else {
        format!("{}{rel_path}", &path[..path.rfind('/').map_or(0, |at| at + 1)])
    };
    format!("{scheme}{host}{}{tail}", without_dot_segments(&merged))
}

/// `path` with its `.` and `..` segments taken out (RFC 3986's remove_dot_segments): a `..`
/// past the root stays at it.
fn without_dot_segments(path: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    let segments: Vec<&str> = path.split('/').collect();
    for (k, seg) in segments.iter().enumerate() {
        let last = k + 1 == segments.len();
        match *seg {
            "." => {
                if last {
                    out.push("");
                }
            }
            ".." => {
                if out.len() > 1 || out.first().is_some_and(|f| !f.is_empty()) {
                    out.pop();
                }
                if last {
                    out.push("");
                }
            }
            s => out.push(s),
        }
    }
    out.join("/")
}

/// The scheme `url` starts with (`https` of `https://...`): letters, digits, `+`, `-` and `.`,
/// starting with a letter, before a `:`. None for a relative address.
fn scheme_of(url: &str) -> Option<&str> {
    let end = url.find(':')?;
    let s = &url[..end];
    (s.starts_with(|c: char| c.is_ascii_alphabetic()) && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))).then_some(s)
}

/// `text` as markdown, read into rich text, its links checked as `MarkdownLinks::default` does
/// (web and mail links only).
pub fn markdown(text: &str) -> RichText {
    markdown_with(text, &MarkdownLinks::default())
}

/// `text` as markdown, read into rich text, its links checked by `links`.
pub fn markdown_with(text: &str, links: &MarkdownLinks) -> RichText {
    markdown_with_options(text, &MarkdownOptions { links: *links, ..Default::default() })
}

/// How the lines of a paragraph are read (`MarkdownOptions::line_breaks`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LineBreaks {
    /// Joined into one line, as CommonMark reads them.
    #[default]
    Joined,
    /// Each on a line of its own, in the one paragraph (GitHub's comments).
    Kept,
    /// Each a paragraph of its own (Web UI's markdown, which makes a `<p>` of each line).
    Paragraphs,
}

/// How markdown is read: which links are clickable, and how a paragraph's lines are read.
#[derive(Clone, Copy, Debug, Default)]
pub struct MarkdownOptions<'a> {
    pub links: MarkdownLinks<'a>,
    pub line_breaks: LineBreaks,
}

/// `text` as markdown, read into rich text as `options` say.
pub fn markdown_with_options(text: &str, options: &MarkdownOptions) -> RichText {
    flatten(markdown_blocks(text, options))
}

/// A block of markdown read by `markdown_blocks`, for an app that draws each block itself: quotes
/// beside a bar, its own space between paragraphs, headings in a style of its own.
#[derive(Clone, Debug, PartialEq)]
pub enum MarkdownBlock {
    /// A heading of `level` (1 to 6), its spans marked as that heading.
    Heading { level: u32, text: RichText },
    /// A paragraph, a list, a code block or a rule.
    Text(RichText),
    /// A quote, read as blocks of its own.
    Quote(Vec<MarkdownBlock>),
    /// A table (GitHub's): its header's cells, each column's alignment, and its rows' cells (as
    /// many as each row has, which may be more or fewer than the header's).
    Table { header: Vec<RichText>, align: Vec<ColumnAlign>, rows: Vec<Vec<RichText>> },
}

/// How a table's column is aligned, from the line under its header.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ColumnAlign {
    /// None given (`---`): as the text runs, left in a left to right language.
    #[default]
    Default,
    Left,
    Center,
    Right,
}

/// `text` as markdown, read into blocks as `options` say (`markdown_with_options` is them as one
/// rich text, quotes slanted).
pub fn markdown_blocks(text: &str, options: &MarkdownOptions) -> Vec<MarkdownBlock> {
    let mut blocks = read_at(text, 0, options.line_breaks);
    resolve_links(&mut blocks, &options.links);
    blocks
}

fn resolve_links(blocks: &mut [MarkdownBlock], links: &MarkdownLinks) {
    for block in blocks {
        match block {
            MarkdownBlock::Heading { text, .. } | MarkdownBlock::Text(text) => {
                for span in &mut text.spans {
                    span.link = span.link.take().and_then(|url| links.resolve(&url));
                }
            }
            MarkdownBlock::Quote(inner) => resolve_links(inner, links),
            MarkdownBlock::Table { header, rows, .. } => {
                for cell in header.iter_mut().chain(rows.iter_mut().flatten()) {
                    for span in &mut cell.spans {
                        span.link = span.link.take().and_then(|url| links.resolve(&url));
                    }
                }
            }
        }
    }
}

/// Blocks as one rich text: a blank line between blocks, a heading on a line of its own, and a
/// quote's text slanted.
fn flatten(blocks: Vec<MarkdownBlock>) -> RichText {
    let mut rich = RichText::new();
    let mut started = false;
    for block in blocks {
        if started {
            rich = rich.paragraph();
        }
        match block {
            MarkdownBlock::Heading { level, text } => {
                rich = rich.heading_spans(text.spans, level);
                // (heading_spans puts what follows on its next line)
                started = false;
            }
            MarkdownBlock::Text(text) => {
                for span in text.spans {
                    rich = rich.span(span);
                }
                started = true;
            }
            MarkdownBlock::Quote(inner) => {
                for mut span in flatten(inner).spans {
                    span.italic |= !span.code;
                    rich = rich.span(span);
                }
                started = true;
            }
            // (A row to a line, its cells between bars)
            MarkdownBlock::Table { header, rows, .. } => {
                for (r, row) in std::iter::once(header).chain(rows).enumerate() {
                    if r > 0 {
                        rich = rich.newline();
                    }
                    for (k, cell) in row.into_iter().enumerate() {
                        if k > 0 {
                            rich = rich.text(" \u{2502} ");
                        }
                        for span in cell.spans {
                            rich = rich.span(span);
                        }
                    }
                }
                started = true;
            }
        }
    }
    rich
}

/// How deep quotes in quotes are read as blocks: deeper, a quote's lines are its text.
const MOST_QUOTED: usize = 32;

/// `text` read into blocks, `depth` quotes deep.
fn read_at(text: &str, depth: usize, breaks: LineBreaks) -> Vec<MarkdownBlock> {
    let mut out = Blocks { blocks: Vec::new(), in_list: false, breaks };
    let lines: Vec<&str> = text.lines().collect();
    let mut i = 0;
    let mut paragraph: Vec<&str> = Vec::new();
    // The columns list items' text starts at: what's indented that far is the item's, so a
    // fence or code under it is read from there (2026-12-03: a fence under an item was code)
    // (Of each list item open, the innermost last: a line less indented than one's text ends
    // it, and its parent's holds again, 2026-12-03: only the innermost was kept, so a fence
    // under the parent after a nested item was read from no item, and swallowed the rest)
    let mut items: Vec<usize> = Vec::new();
    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim_start();
        // (In columns, a tab to the next multiple of four, as CommonMark counts: 2026-12-03, a
        // tab-indented line counted one and was a paragraph)
        let mut indent = columns(line);
        if !trimmed.is_empty() {
            while items.last().is_some_and(|&t| indent < t) {
                items.pop();
            }
        }
        let base = items.last().copied().filter(|&t| t <= indent).unwrap_or(0);
        indent -= base;
        // A paragraph's line underlined: a heading
        if !paragraph.is_empty() && !trimmed.is_empty() && indent < 4 {
            let t = trimmed.trim_end();
            if t.chars().all(|c| c == '=') || (t.chars().all(|c| c == '-') && t.len() >= 2) {
                let level = if t.starts_with('=') { 1 } else { 2 };
                let title = paragraph.join(" ");
                paragraph.clear();
                out.heading(&title, level);
                i += 1;
                continue;
            }
        }
        if trimmed.is_empty() {
            out.paragraph(&mut paragraph);
            i += 1;
            continue;
        }
        if let Some((mark, len)) = fence_of(trimmed).filter(|_| indent < 4) {
            out.paragraph(&mut paragraph);
            let mut code = Vec::new();
            i += 1;
            // (Ended too by a line under a list item that's no longer the item's, which the item
            // ends with: 2026-12-03, a fence never closed took the next item and all after it)
            let outside = |l: &str| base > 0 && !l.trim().is_empty() && columns(l) < base;
            while i < lines.len() && !closes(&strip_columns(lines[i], base), mark, len) && !outside(lines[i]) {
                code.push(strip_columns(lines[i], base + indent));
                i += 1;
            }
            out.code_block(&code.iter().map(String::as_str).collect::<Vec<_>>());
            if i < lines.len() && !outside(lines[i]) {
                i += 1;
            }
            continue;
        }
        // (A list item indented under another is the list's, not code)
        if indent >= 4 && paragraph.is_empty() && !(out.in_list && list_item(trimmed).is_some()) {
            let mut code = Vec::new();
            while i < lines.len() && (lines[i].trim().is_empty() || columns(lines[i]) >= base + 4) {
                code.push(strip_columns(lines[i], base + 4));
                i += 1;
            }
            while code.last().is_some_and(|l| l.trim().is_empty()) {
                code.pop();
            }
            out.code_block(&code.iter().map(String::as_str).collect::<Vec<_>>());
            continue;
        }
        if let Some(level) = heading_level(trimmed) {
            out.paragraph(&mut paragraph);
            // (A closing run of `#`s goes only after a space, or as the whole title: `# C#` keeps
            // its `#`, 2026-12-03)
            let title = trimmed[level..].trim();
            let bare = title.trim_end_matches('#');
            let title = if bare.is_empty() || bare.ends_with([' ', '\t']) { bare.trim_end() } else { title };
            out.heading(title, level as u32);
            i += 1;
            continue;
        }
        if is_rule(trimmed) {
            out.paragraph(&mut paragraph);
            out.block();
            out.add(|r| r.text("\u{2500}".repeat(24)));
            i += 1;
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix('>') {
            out.paragraph(&mut paragraph);
            let mut quoted = vec![rest.strip_prefix(' ').unwrap_or(rest)];
            i += 1;
            while i < lines.len() && let Some(rest) = lines[i].trim_start().strip_prefix('>') {
                quoted.push(rest.strip_prefix(' ').unwrap_or(rest));
                i += 1;
            }
            // Read as blocks, its lines kept: a fenced example in it stays code, and what's in
            // that stays text (2026-12-03: its lines were joined and read as one paragraph, so an
            // example's link became one). Only so deep in other quotes
            let inner = if depth < MOST_QUOTED { read_at(&quoted.join("\n"), depth + 1, breaks) } else { vec![MarkdownBlock::Text(RichText::new().text(quoted.join("\n")))] };
            out.blocks.push(MarkdownBlock::Quote(inner));
            out.in_list = false;
            continue;
        }
        if let Some((marker, rest)) = list_item(trimmed) {
            out.paragraph(&mut paragraph);
            out.list_line();
            let depth = (base + indent) / 2;
            // (Its text starts after the marker and its space)
            items.push(base + indent + (trimmed.len() - rest.len()));
            out.add(|r| r.text("  ".repeat(depth)));
            let (marker, rest) = match task_of(rest) {
                Some((done, rest)) => (if done { "\u{2611}".to_string() } else { "\u{2610}".to_string() }, rest),
                None => (marker, rest),
            };
            out.add(|r| r.text(format!("{marker} ")));
            out.inline(rest, Style::default());
            i += 1;
            continue;
        }
        // A table: a header row of `|` cells, the line under it, then its rows (a line starting
        // with `|` without the line under it is text)
        // A table: a header row, the rule under it with as many cells, and rows, their outer
        // pipes optional as GitHub reads them (2026-12-03: one without them was a paragraph)
        // (Straight after a paragraph's line too, as GitHub reads it, 2026-12-03)
        if has_pipe(trimmed) && lines.get(i + 1).is_some_and(|next| is_table_rule(next.trim()) && cells(next.trim()).len() == cells(trimmed).len()) {
            out.paragraph(&mut paragraph);
            let align = cells(lines[i + 1].trim()).iter().map(|c| align_of(c)).collect();
            let header = row_of(trimmed);
            i += 2;
            // (Ending where another block starts, though it holds a pipe: a heading was a row,
            // 2026-12-03)
            let mut rows = Vec::new();
            while i < lines.len() && has_pipe(lines[i].trim()) && !starts_block(lines[i].trim_start()) {
                rows.push(row_of(lines[i].trim()));
                i += 1;
            }
            out.blocks.push(MarkdownBlock::Table { header, align, rows });
            out.in_list = false;
            continue;
        }
        paragraph.push(trimmed.trim_end());
        i += 1;
    }
    out.paragraph(&mut paragraph);
    out.blocks
}

/// The blocks being read, whether the last was a list item or table row (so the next of those
/// goes on its next line), and how a paragraph's lines are read.
struct Blocks {
    blocks: Vec<MarkdownBlock>,
    in_list: bool,
    breaks: LineBreaks,
}

impl Blocks {
    /// Starts a text block.
    fn block(&mut self) {
        self.blocks.push(MarkdownBlock::Text(RichText::new()));
        self.in_list = false;
    }

    /// Adds to the text block last started.
    fn add(&mut self, f: impl FnOnce(RichText) -> RichText) {
        if !matches!(self.blocks.last(), Some(MarkdownBlock::Text(_))) {
            self.block();
        }
        if let Some(MarkdownBlock::Text(rich)) = self.blocks.last_mut() {
            *rich = f(std::mem::take(rich));
        }
    }

    /// Starts a list item: on the next line after another, otherwise as a block.
    fn list_line(&mut self) {
        if self.in_list {
            self.add(RichText::newline);
        } else {
            self.block();
        }
        self.in_list = true;
    }

    fn heading(&mut self, title: &str, level: u32) {
        // (Its inline marks kept: links, code and emphasis, 2026-12-03: it was its plain text)
        let text = RichText::new().heading_spans(inline_spans(title, Style::default()), level);
        self.blocks.push(MarkdownBlock::Heading { level: level.max(1), text });
        self.in_list = false;
    }

    /// A paragraph of `lines`, read as `breaks` says.
    fn paragraph(&mut self, lines: &mut Vec<&str>) {
        if lines.is_empty() {
            return;
        }
        match self.breaks {
            LineBreaks::Joined => {
                let text = lines.join(" ");
                self.block();
                self.inline(&text, Style::default());
            }
            LineBreaks::Kept => {
                self.block();
                for (k, line) in lines.iter().enumerate() {
                    if k > 0 {
                        self.add(RichText::newline);
                    }
                    self.inline(line, Style::default());
                }
            }
            LineBreaks::Paragraphs => {
                for line in lines.iter() {
                    self.block();
                    self.inline(line, Style::default());
                }
            }
        }
        lines.clear();
    }

    fn code_block(&mut self, lines: &[&str]) {
        self.block();
        for (k, line) in lines.iter().enumerate() {
            if k > 0 {
                self.add(RichText::newline);
            }
            self.add(|r| r.code(if line.is_empty() { " " } else { line }));
        }
    }

    /// Inline text: emphasis, code, links and escapes.
    fn inline(&mut self, text: &str, style: Style) {
        let spans = inline_spans(text, style);
        self.add(|mut r| {
            for span in spans {
                r = r.span(span);
            }
            r
        });
    }
}

/// A fence opening a code block: its mark and how many of it.
fn fence_of(line: &str) -> Option<(char, usize)> {
    let mark = line.chars().next().filter(|c| *c == '`' || *c == '~')?;
    let len = line.chars().take_while(|c| *c == mark).count();
    // (A backtick fence's info string has no backtick)
    (len >= 3 && !(mark == '`' && line[len..].contains('`'))).then_some((mark, len))
}

/// Whether `line` closes a fence of `len` `mark`s: at least as many, and nothing after but
/// spaces.
/// The columns `line`'s leading spaces and tabs take, a tab to the next multiple of four.
fn columns(line: &str) -> usize {
    let mut n = 0;
    for c in line.chars() {
        match c {
            ' ' => n += 1,
            '\t' => n += 4 - n % 4,
            _ => break,
        }
    }
    n
}

/// `line` with up to `n` columns of its leading spaces and tabs taken off, what's left of a tab
/// that crosses the `n`th column kept as spaces.
fn strip_columns(line: &str, n: usize) -> String {
    let mut col = 0;
    for (at, c) in line.char_indices() {
        if col >= n {
            return format!("{}{}", " ".repeat(col - n), &line[at..]);
        }
        match c {
            ' ' => col += 1,
            '\t' => col += 4 - col % 4,
            _ => return line[at..].to_string(),
        }
    }
    " ".repeat(col.saturating_sub(n))
}

fn closes(line: &str, mark: char, len: usize) -> bool {
    let t = line.trim_start();
    if columns(line) >= 4 {
        return false;
    }
    let n = t.chars().take_while(|c| *c == mark).count();
    n >= len && t[n..].trim().is_empty()
}

fn cells(row: &str) -> Vec<&str> {
    // (Split on pipes that aren't escaped: `\|` is a cell's text, its escape taken off when the
    // cell is read, 2026-12-03)
    let row = row.trim();
    let b = row.as_bytes();
    let mut out = Vec::new();
    let (mut start, mut i) = (0, 0);
    while i < b.len() {
        match b[i] {
            b'\\' => i += 1,
            b'|' => {
                out.push(&row[start..i]);
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    out.push(&row[start.min(row.len())..]);
    // (A pipe opening or closing the row bounds it: no cell of its own)
    if row.starts_with('|') {
        out.remove(0);
    }
    if out.len() > 1 && out.last().is_some_and(|c| c.is_empty()) {
        out.pop();
    }
    out.into_iter().map(str::trim).collect()
}

/// A table row's cells, each read inline.
fn row_of(row: &str) -> Vec<RichText> {
    cells(row).iter().map(|cell| inline_spans(cell, Style::default()).into_iter().fold(RichText::new(), RichText::span)).collect()
}

/// A column's alignment from its cell in the line under the header (`:--`, `:-:`, `--:`).
fn align_of(cell: &str) -> ColumnAlign {
    match (cell.starts_with(':'), cell.ends_with(':') && cell.len() > 1) {
        (true, true) => ColumnAlign::Center,
        (false, true) => ColumnAlign::Right,
        (true, false) => ColumnAlign::Left,
        (false, false) => ColumnAlign::Default,
    }
}

/// The line under a table's header: `|---|:-:|`.
fn is_table_rule(line: &str) -> bool {
    has_pipe(line) && line.contains('-') && cells(line).iter().all(|c| !c.is_empty() && c.chars().all(|ch| matches!(ch, '-' | ':')))
}

/// Whether `line` (its indent taken off) starts a block other than a paragraph: a heading, a
/// fence, a quote, a list item or a rule.
fn starts_block(line: &str) -> bool {
    heading_level(line).is_some() || fence_of(line).is_some() || line.starts_with('>') || list_item(line).is_some() || is_rule(line)
}

/// Whether `line` holds a pipe that isn't escaped: one a table row can be split at.
fn has_pipe(line: &str) -> bool {
    let b = line.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 1,
            b'|' => return true,
            _ => {}
        }
        i += 1;
    }
    false
}

fn heading_level(line: &str) -> Option<usize> {
    let level = line.bytes().take_while(|&b| b == b'#').count();
    ((1..=6).contains(&level) && line[level..].starts_with([' ', '\t']) || (1..=6).contains(&level) && line.len() == level).then_some(level)
}

fn is_rule(line: &str) -> bool {
    let t: String = line.chars().filter(|c| !c.is_whitespace()).collect();
    t.len() >= 3 && ["-", "*", "_"].iter().any(|m| t.chars().all(|c| c.to_string() == *m))
}

/// A list item's marker as shown and the rest of its line.
fn list_item(line: &str) -> Option<(String, &str)> {
    for bullet in ["- ", "* ", "+ "] {
        if let Some(rest) = line.strip_prefix(bullet) {
            return Some(("\u{2022}".into(), rest));
        }
    }
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    if (1..=9).contains(&digits) && line[digits..].starts_with(". ") || (1..=9).contains(&digits) && line[digits..].starts_with(") ") {
        return Some((line[..digits + 1].replace(')', "."), &line[digits + 2..]));
    }
    None
}

fn task_of(rest: &str) -> Option<(bool, &str)> {
    let done = if rest.starts_with("[ ] ") {
        false
    } else if rest.starts_with("[x] ") || rest.starts_with("[X] ") {
        true
    } else {
        return None;
    };
    Some((done, &rest[4..]))
}

/// How far ahead a closing mark (emphasis, a code span's backticks) is looked for: one that
/// doesn't close within it is text, so a line of marks that never close takes work in step with
/// its length.
const MOST_INLINE: usize = 4096;

#[cfg(test)]
thread_local! {
    /// Bytes looked through for closing marks, to prove the work is bounded.
    static SCANNED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}


/// The end of the window a closing mark is looked for in, from byte `from` of `text`: at most
/// `MOST_INLINE` bytes on, on a character's start.
fn window_end(text: &str, from: usize) -> usize {
    let mut end = text.len().min(from.saturating_add(MOST_INLINE));
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    end
}

/// The marks emphasis opens and closes with, the longest first.
const MARKS: [&str; 5] = ["**", "__", "~~", "*", "_"];

/// A run of inline text read once (2026-12-03: an opener that never closed looked through the
/// next `MOST_INLINE` bytes for its closer, so a line of them took seconds a megabyte; and an
/// emphasis closer inside a code span or a link was taken, breaking them up): which backtick
/// runs close code spans, which brackets and parentheses pair, the links and images, and where
/// each kind of emphasis may close, none of them inside a code span or a link, as CommonMark
/// reads code spans and links before emphasis. Each opener finds its closer by halving.
struct Inline {
    /// For a backtick run opening a code span, where its closing run starts, and how long both are.
    ticks: std::collections::HashMap<usize, (usize, usize)>,
    /// For a `[`, or the `[` of a `![`, read as a link or image: its label's bytes, its address
    /// (escapes taken out), and the bytes it takes from the `[`.
    links: std::collections::HashMap<usize, (usize, usize, String, usize)>,
    /// For a `<` starting an autolink, where its `>` is.
    autolinks: std::collections::HashMap<usize, usize>,
    /// For each of `MARKS`, the places it may close emphasis, in order.
    closers: [Vec<usize>; 5],
}

impl Inline {
    /// `text` read: its links only with `links` (a link's label has none of its own, but may
    /// hold images, as a README's badges do).
    fn new(text: &str, links_here: bool) -> Inline {
        let b = text.as_bytes();
        // Backtick runs, each opening on the next run as long within the window. A run after a
        // backslash opens with its backtick escaped (the rest of it, when it has more), but
        // closes whole: in code a backslash is the code's (2026-12-03: `path\` never closed)
        let mut runs: Vec<(usize, usize, bool)> = Vec::new();
        let mut i = 0;
        while i < b.len() {
            match b[i] {
                b'\\' if b.get(i + 1) == Some(&b'`') => {
                    let n = b[i + 1..].iter().take_while(|&&c| c == b'`').count();
                    runs.push((i + 1, n, true));
                    i += 1 + n;
                }
                b'\\' => i += 2,
                b'`' => {
                    let n = b[i..].iter().take_while(|&&c| c == b'`').count();
                    runs.push((i, n, false));
                    i += n;
                }
                _ => i += 1,
            }
        }
        let mut by_len: std::collections::HashMap<usize, Vec<usize>> = std::collections::HashMap::new();
        for (k, r) in runs.iter().enumerate() {
            by_len.entry(r.1).or_default().push(k);
        }
        let mut ticks = std::collections::HashMap::new();
        let mut taken: Vec<(usize, usize)> = Vec::new();
        let mut k = 0;
        while k < runs.len() {
            let (at, n, escaped) = runs[k];
            let (at, n) = if escaped { (at + 1, n - 1) } else { (at, n) };
            // The next run as long, unless it reaches past the window (it may go on past it)
            let end = window_end(text, at + n);
            let next = (n > 0).then(|| by_len.get(&n)).flatten().and_then(|list| list.get(list.partition_point(|&j| j <= k)).copied());
            match next.filter(|&j| runs[j].0 + n < end || (runs[j].0 + n <= end && end == text.len())) {
                Some(j) => {
                    ticks.insert(at, (runs[j].0, n));
                    taken.push((at, runs[j].0 + n));
                    k = j + 1;
                }
                None => k += 1,
            }
        }
        // Autolinks, as code spans, before brackets and emphasis: what's in one is its address
        // (2026-12-03: a `*` in one closed emphasis, and the autolink wasn't read). Read up to
        // the first `>`, space or `<`, which ends a candidate that isn't one, so each byte is
        // read once along a line of them (2026-12-03: each looked through the rest of the line)
        let mut autolinks = std::collections::HashMap::new();
        let mut i = 0;
        while i < b.len() {
            if let Some(&(end, n)) = ticks.get(&i) {
                i = end + n;
                continue;
            }
            match b[i] {
                b'\\' => i += 2,
                b'<' => {
                    let ends = text[i + 1..].find(|c: char| c == '>' || c == '<' || c.is_whitespace()).map(|e| e + 1);
                    #[cfg(test)]
                    SCANNED.with(|s| s.set(s.get() + ends.unwrap_or(b.len() - i)));
                    let Some(e) = ends else { break };
                    let inside = &text[i + 1..i + e];
                    if b[i + e] == b'>' && (inside.starts_with("https://") || inside.starts_with("http://") || inside.starts_with("mailto:")) {
                        autolinks.insert(i, i + e);
                        taken.push((i, i + e + 1));
                        i += e + 1;
                    } else {
                        i += e;
                    }
                }
                _ => i += 1,
            }
        }
        merge_ranges(&mut taken);
        let in_code = |at: usize, taken: &[(usize, usize)]| {
            let k = taken.partition_point(|r| r.1 <= at);
            taken.get(k).is_some_and(|r| r.0 <= at)
        };
        // Brackets and parentheses paired in one pass each, passing over escapes and code
        let mut open = Vec::new();
        let mut closes = std::collections::HashMap::new();
        let mut i = 0;
        while i < b.len() {
            if let Some(&(end, n)) = ticks.get(&i) {
                i = end + n;
                continue;
            }
            if let Some(&end) = autolinks.get(&i) {
                i = end + 1;
                continue;
            }
            match b[i] {
                b'\\' => i += 1,
                b'[' => open.push(i),
                b']' => {
                    if let Some(at) = open.pop() {
                        closes.insert(at, i);
                    }
                }
                _ => {}
            }
            i += 1;
        }
        // Links and images, in order: what they take is no emphasis's
        let mut starts: Vec<usize> = closes.keys().copied().collect();
        starts.sort_unstable();
        let mut links = std::collections::HashMap::new();
        let mut last_end = 0;
        for at in starts {
            let image = at > 0 && b[at - 1] == b'!';
            if at < last_end || in_code(at, &taken) || !links_ok(links_here, image) {
                continue;
            }
            if let Some(link) = link_at(text, at, closes[&at]) {
                let from = at - usize::from(image);
                last_end = at + link.3;
                taken.push((from, last_end));
                links.insert(at, link);
            }
        }
        merge_ranges(&mut taken);
        // Where each mark may close: after something other than a space, not escaped, not one of
        // a pair (for a single mark), not before a letter (for `_`), and in no code or link
        let closers = MARKS.map(|m| {
            let mut out = Vec::new();
            let mut i = 0;
            while let Some(found) = text.get(i..).and_then(|t| t.find(m)) {
                let at = i + found;
                let before = text[..at].chars().next_back();
                let after = text[at + m.len()..].chars().next();
                let doubled = m.len() == 1 && after == m.chars().next();
                let in_word = m.starts_with('_') && after.is_some_and(char::is_alphanumeric);
                if before.is_some_and(|c| !c.is_whitespace()) && !doubled && !in_word && b[at - 1] != b'\\' && !in_code(at, &taken) {
                    out.push(at);
                }
                i = at + m.len().max(if doubled { 2 } else { 1 });
            }
            out
        });
        Inline { ticks, links, autolinks, closers }
    }

    /// Where emphasis opened with mark `k` of `MARKS`, its text starting at byte `from`,
    /// closes: the first closer after it, within the window (a pair straddling its end isn't
    /// taken).
    fn closer(&self, text: &str, k: usize, from: usize) -> Option<usize> {
        let list = &self.closers[k];
        let at = *list.get(list.partition_point(|&c| c <= from))?;
        (at + MARKS[k].len() <= window_end(text, from)).then_some(at)
    }
}

/// `ranges` in order, those that overlap or touch made one: so they're in order of their ends
/// too, which finding the one holding a place by halving needs (2026-12-03: a link holding a code
/// span ended after it, and a place in the link past the code read as in none).
fn merge_ranges(ranges: &mut Vec<(usize, usize)>) {
    ranges.sort_unstable();
    let mut out: Vec<(usize, usize)> = Vec::with_capacity(ranges.len());
    for &(a, b) in ranges.iter() {
        match out.last_mut() {
            Some(last) if a <= last.1 => last.1 = last.1.max(b),
            _ => out.push((a, b)),
        }
    }
    *ranges = out;
}

/// Whether a link or image may start here: images always, links only where links are read.
fn links_ok(links_here: bool, image: bool) -> bool {
    links_here || image
}

/// How deep parentheses in a link's address may nest (CommonMark asks for at least 32): a run
/// of `[a](` never has each read the rest of the window.
const MOST_PARENS: usize = 32;

/// `[label](url)` whose `[` is at byte `at` of `text` and `]` at `close`: the label's bytes,
/// the address (its escapes taken out), and the bytes it takes from the `[`. The address may
/// hold balanced parentheses (`foo(bar)`) and escaped ones, or be in angle brackets (spaces and
/// parentheses then too), and a title may follow it. Read in order, address then title, with
/// only ASCII spaces between, as CommonMark reads them (2026-12-03: a non-breaking space before
/// the address sliced inside it and panicked; a `(` in a quoted title paired with the link's
/// `)`, and the link wasn't read).
fn link_at(text: &str, at: usize, close: usize) -> Option<(usize, usize, String, usize)> {
    let open = close + 1;
    if text.as_bytes().get(open) != Some(&b'(') {
        return None;
    }
    let after = &text[open + 1..];
    let b = &after.as_bytes()[..window_end(after, 0)];
    let lead = b.iter().take_while(|c| c.is_ascii_whitespace()).count();
    // A destination in angle brackets: what they hold (its brackets went with it, 2026-12-03)
    if b.get(lead) == Some(&b'<') {
        let mut k = lead + 1;
        while k < b.len() && !matches!(b[k], b'>' | b'<' | b'\n') {
            k += if b[k] == b'\\' { 2 } else { 1 };
        }
        if b.get(k) == Some(&b'>') {
            let inside = &after[lead + 1..k];
            let paren = title_close(b, k + 1)?;
            return Some((at + 1, close, unescaped(inside), open + 1 + paren + 1 - at));
        }
        return None;
    }
    // Otherwise up to a space, or a `)` its own parentheses don't close; no control characters
    let mut k = lead;
    let mut depth = 0usize;
    while k < b.len() {
        match b[k] {
            b'\\' if b.get(k + 1).is_some_and(u8::is_ascii_punctuation) => k += 1,
            b'(' => {
                depth += 1;
                if depth > MOST_PARENS {
                    return None;
                }
            }
            b')' if depth == 0 => break,
            b')' => depth -= 1,
            c if c.is_ascii_whitespace() || c.is_ascii_control() => break,
            _ => {}
        }
        k += 1;
    }
    if depth > 0 {
        return None;
    }
    let raw = &after[lead..k];
    let paren = title_close(b, k)?;
    Some((at + 1, close, unescaped(raw), open + 1 + paren + 1 - at))
}

/// Where a link's `)` is in `b` (what follows its `(`), after its address ends at byte `k`:
/// spaces, then perhaps a title in `"`, `'` or parentheses after a space, closed by its own mark
/// (escapes passed over), spaces, and the `)`. None when anything else comes (2026-12-03: the
/// first `)` closed the link, and a title's `(v2)` left `")` shown).
fn title_close(b: &[u8], k: usize) -> Option<usize> {
    let spaces = |mut k: usize| {
        while b.get(k).is_some_and(u8::is_ascii_whitespace) {
            k += 1;
        }
        k
    };
    let mut j = spaces(k);
    if b.get(j) == Some(&b')') {
        return Some(j);
    }
    let close = match b.get(j)? {
        b'"' if j > k => b'"',
        b'\'' if j > k => b'\'',
        b'(' if j > k => b')',
        _ => return None,
    };
    j += 1;
    while j < b.len() && b[j] != close {
        if close == b')' && b[j] == b'(' {
            return None;
        }
        j += if b[j] == b'\\' { 2 } else { 1 };
    }
    (j < b.len()).then_some(())?;
    let j = spaces(j + 1);
    (b.get(j) == Some(&b')')).then_some(j)
}

/// `text` with its backslash escapes taken out (`\)` is `)`).
fn unescaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match chars.peek() {
            Some(&n) if c == '\\' && n.is_ascii_punctuation() => {
                out.push(n);
                chars.next();
            }
            _ => out.push(c),
        }
    }
    out
}

/// How deep emphasis inside emphasis is read: deeper, the text is shown as it's written.
const MOST_NESTED: usize = 32;

/// Inline text read into spans.
fn inline_spans(text: &str, style: Style) -> Vec<RichSpan> {
    inline_at(text, style, 0, true)
}

/// `inline_spans` of text `depth` marks deep, links read in it only with `links_here`: a
/// link's label has none of its own, and emphasis is read only `MOST_NESTED` deep, so nested
/// input never runs out of stack (2026-12-03: each nested `[label](url)` was read again inside
/// the last, and rebuilt its bracket map, until the stack ran out).
fn inline_at(text: &str, style: Style, depth: usize, links_here: bool) -> Vec<RichSpan> {
    if depth > MOST_NESTED {
        return vec![style.span(text)];
    }
    let index = Inline::new(text, links_here);
    let mut spans: Vec<RichSpan> = Vec::new();
    let mut plain = String::new();
    let flush = |plain: &mut String, spans: &mut Vec<RichSpan>| {
        if !plain.is_empty() {
            spans.push(style.span(std::mem::take(plain)));
        }
    };
    let b = text.as_bytes();
    let mut i = 0;
    while i < text.len() {
        let rest = &text[i..];
        // An escaped mark is the mark
        if b[i] == b'\\' && i + 1 < text.len() && b[i + 1].is_ascii_punctuation() {
            plain.push(b[i + 1] as char);
            i += 2;
            continue;
        }
        if b[i] == b'`' {
            let ticks = rest.bytes().take_while(|&c| c == b'`').count();
            let fence = &rest[..ticks];
            if let Some(&(close, _)) = index.ticks.get(&i) {
                let end = close - i - ticks;
                flush(&mut plain, &mut spans);
                // (As CommonMark: one space off each end when both have one and it isn't all
                // spaces; nothing else, 2026-12-03)
                let code = &rest[ticks..ticks + end];
                let code = if code.len() >= 2 && code.starts_with(' ') && code.ends_with(' ') && !code.bytes().all(|c| c == b' ') { &code[1..code.len() - 1] } else { code };
                spans.push(RichSpan { code: true, ..RichSpan::new(code) });
                i += ticks + end + ticks;
                continue;
            }
            // (A run that doesn't close is text, all of it, not looked at again for each tick)
            plain.push_str(fence);
            i += ticks;
            continue;
        }
        // ![alt](src): its alt text; [text](url): a link
        let image = rest.starts_with("![");
        if (image || b[i] == b'[') && let Some((from, to, url, used)) = index.links.get(&(i + usize::from(image))) {
            let (label, url, used) = (&text[*from..*to], url.clone(), *used);
            flush(&mut plain, &mut spans);
            if image {
                spans.push(Style { italic: true, ..style }.span(label));
            } else {
                // (Read without links of its own, but its images read: a README's badges)
                // (One link, however many styles its text is in)
                for (k, mut s) in inline_at(label, style, depth + 1, false).into_iter().enumerate() {
                    s.link = Some(url.clone());
                    s.link_continued = k > 0;
                    spans.push(s);
                }
            }
            i += usize::from(image) + used;
            continue;
        }
        // <https://...>
        if let Some(&end) = index.autolinks.get(&i) {
            let inside = &text[i + 1..end];
            flush(&mut plain, &mut spans);
            spans.push(RichSpan { link: Some(inside.to_string()), ..style.span(inside) });
            i = end + 1;
            continue;
        }
        // Emphasis: the longest mark first
        let mark = MARKS.iter().position(|m| rest.starts_with(m));
        if let Some(k) = mark {
            let m = MARKS[k];
            // (`_` inside a word, as in snake_case, isn't emphasis)
            let in_word = m.starts_with('_') && text[..i].chars().next_back().is_some_and(char::is_alphanumeric);
            let opens = rest[m.len()..].chars().next().is_some_and(|c| !c.is_whitespace());
            if !in_word && opens && let Some(end) = index.closer(text, k, i + m.len()).map(|at| at - i - m.len()) {
                flush(&mut plain, &mut spans);
                let inner = &rest[m.len()..m.len() + end];
                let styled = match m {
                    "**" | "__" => Style { bold: true, ..style },
                    "~~" => Style { strike: true, ..style },
                    _ => Style { italic: true, ..style },
                };
                spans.extend(inline_at(inner, styled, depth + 1, links_here));
                i += m.len() + end + m.len();
                continue;
            }
        }
        let c = rest.chars().next().unwrap_or(' ');
        plain.push(c);
        i += c.len_utf8();
    }
    flush(&mut plain, &mut spans);
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spans(text: &str) -> Vec<RichSpan> {
        markdown(text).spans
    }

    fn texts(text: &str) -> String {
        markdown(text).plain_text()
    }

    #[test]
    fn headings_paragraphs_and_inline_marks_are_read() {
        let s = spans("# Title\n\nSome **bold** and *slanted* and `code` and ~~gone~~.\nSame paragraph.");
        assert_eq!(s[0].heading, Some(1));
        assert_eq!(s[0].text, "Title");
        let bold = s.iter().find(|s| s.text == "bold").unwrap();
        assert_eq!(bold.weight, Some(700));
        assert!(s.iter().find(|s| s.text == "slanted").unwrap().italic);
        assert!(s.iter().find(|s| s.text == "code").unwrap().code);
        assert!(s.iter().find(|s| s.text == "gone").unwrap().strikethrough);
        assert_eq!(texts("# Title\n\nSome **bold** text.\nSame paragraph."), "Title\nSome bold text. Same paragraph.");
        assert_eq!(texts("Title\n=====\nText"), "Title\nText");
    }

    #[test]
    fn links_lists_code_quotes_and_tables_read_as_shown() {
        // (2026-12-03: `[draft] and [docs](...)` made all of `draft] and [docs` the link)
        let s = spans("[draft] and [docs](https://example.com)");
        assert_eq!(s.iter().filter(|s| s.link.is_some()).map(|s| s.text.as_str()).collect::<Vec<_>>(), vec!["docs"]);
        assert_eq!(texts("[draft] and [docs](https://example.com)"), "[draft] and docs");
        assert_eq!(texts("[a [b] c](u) \\[x](y)"), "a [b] c [x](y)");
        let s = spans("See [the docs](https://example.com) or <https://x.dev>. ![logo](a.png)");
        assert_eq!(s.iter().find(|s| s.text == "the docs").unwrap().link.as_deref(), Some("https://example.com"));
        assert_eq!(s.iter().find(|s| s.text == "https://x.dev").unwrap().link.as_deref(), Some("https://x.dev"));
        assert!(s.iter().find(|s| s.text == "logo").unwrap().italic);
        assert_eq!(texts("- one\n- two\n  - inner\n1. first\n- [x] done\n- [ ] todo"), "\u{2022} one\n\u{2022} two\n  \u{2022} inner\n1. first\n\u{2611} done\n\u{2610} todo");
        assert_eq!(texts("Before\n\n```rust\nfn a() {}\n\n```\nAfter"), "Before\n\nfn a() {}\n \n\nAfter");
        assert!(spans("```\nlet x = 1;\n```").iter().all(|s| s.code || s.text.trim().is_empty()));
        assert_eq!(texts("> quoted\n> more"), "quoted more");
        assert_eq!(texts("| a | b |\n|---|:-:|\n| 1 | 2 |"), "a \u{2502} b\n1 \u{2502} 2");
    }

    /// A longer fence holding a shorter one (2026-12-03) closed at the shorter, and a list
    /// item indented four spaces under another read as code.
    #[test]
    fn a_fence_closes_only_at_its_own_length_and_nested_list_items_stay_items() {
        let s = spans("````md\n```\n[a](https://x.dev)\n```\n````\nAfter");
        assert!(s.iter().all(|s| s.link.is_none()), "the example stays code");
        assert_eq!(texts("````md\n```\nx\n```\n````\nAfter"), "```\nx\n```\n\nAfter");
        assert_eq!(texts("```\na\n``` not closed\n```"), "a\n``` not closed");
        let s = spans("- parent\n    - child");
        assert!(s.iter().all(|s| !s.code));
        assert_eq!(texts("- parent\n    - child"), "\u{2022} parent\n    \u{2022} child");
    }

    /// A line of `[`s with no link (2026-12-03) looked through the rest of the line for each, and
    /// marks that never close the same: a long one took minutes. And a line starting with `|`
    /// was taken for a table row, `|---|` alone dropped.
    #[test]
    fn marks_that_never_close_take_work_in_step_with_the_line_and_pipes_alone_are_text() {
        let line = format!("{}](x", "[".repeat(20_000));
        SCANNED.with(|s| s.set(0));
        assert_eq!(texts(&line), line);
        assert!(SCANNED.with(|s| s.get()) <= 2 * line.len(), "{}", SCANNED.with(|s| s.get()));
        let stars = "*a ".repeat(5_000);
        SCANNED.with(|s| s.set(0));
        assert_eq!(texts(&stars), stars.trim_end());
        assert!(SCANNED.with(|s| s.get()) <= (MOST_INLINE + 4) * 5_000 * 2);
        assert_eq!(texts("|---|\n| just text |"), "|---| | just text |");
        // (2026-12-03: a run of `<` with no `>`, or of backticks that never close, was looked
        // through again for each)
        for line in ["<".repeat(20_000), format!("a {}", "`".repeat(20_000)), format!("{}x", "<a ".repeat(7_000))] {
            SCANNED.with(|s| s.set(0));
            assert!(texts(&line) == line, "read as written");
            assert!(SCANNED.with(|s| s.get()) <= 2 * line.len() + MOST_INLINE * 4, "{}", SCANNED.with(|s| s.get()));
        }
        // (2026-12-03: a `**` across the window's end panicked)
        let long = format!("*{}**x", "a".repeat(MOST_INLINE - 1));
        assert_eq!(texts(&long), long);
        assert_eq!(texts("| a |\n|---|\n| 1 |\nAfter"), "a\n1\n\nAfter");
    }

    #[test]
    fn marks_that_dont_close_or_are_escaped_or_inside_words_stay_as_written() {
        assert_eq!(texts("a * b and snake_case_name and \\*not\\*"), "a * b and snake_case_name and *not*");
        assert_eq!(texts("**open only"), "**open only");
        assert_eq!(texts("[not a link] and `unclosed"), "[not a link] and `unclosed");
        assert_eq!(texts("<div>html</div>"), "<div>html</div>");
    }

    /// Deeply nested links and emphasis neither crash nor take long: a link's label is read
    /// without links in it, and emphasis inside emphasis only so deep (2026-12-03: each
    /// nested `[label](url)` was read again inside the last, on the stack, and rebuilt its
    /// bracket map, so a file of them ran out of stack).
    #[test]
    fn deeply_nested_links_and_emphasis_are_read_without_running_out_of_stack() {
        let n = 20_000;
        let nested = format!("{}x{}", "[".repeat(n), "](u)".repeat(n));
        let shown = texts(&nested);
        assert!(shown.contains('x'), "the text is still there");
        let linked: Vec<_> = spans(&nested).into_iter().filter(|s| s.link.is_some()).collect();
        assert!(linked.iter().all(|s| s.link.as_deref() == Some("u")));
        // A link inside a label isn't a link of its own: its text is the outer link's
        let s = spans("[see [inner](a) here](b)");
        assert!(s.iter().filter(|s| s.link.is_some()).all(|s| s.link.as_deref() == Some("b")), "{s:?}");
        // Emphasis nested deeper than is read is shown as it's written, with no crash
        let deep = format!("{}x{}", "*_".repeat(n), "_*".repeat(n));
        assert!(texts(&deep).contains('x'));
    }

    /// A link's address may hold balanced parentheses, and escaped ones (2026-12-03: it ended
    /// at the first `)`, leaving the last one shown).
    #[test]
    fn a_links_address_keeps_its_balanced_parentheses() {
        let link = |t: &str| spans(t).into_iter().find_map(|s| s.link);
        assert_eq!(link("[docs](https://example.com/api/foo(bar))").as_deref(), Some("https://example.com/api/foo(bar)"));
        assert_eq!(texts("[docs](https://example.com/api/foo(bar)) after"), "docs after");
        assert_eq!(link(r"[docs](https://example.com/a\)b)").as_deref(), Some("https://example.com/a)b"));
        // Unbalanced: no link, shown as written
        assert_eq!(link("[docs](https://example.com/(open"), None);
    }

    /// A code span closes only on a run of as many backticks as opened it: a longer run inside
    /// it is its text (2026-12-03: one backtick closed on the first of two, leaving the second).
    #[test]
    fn a_code_span_closes_only_on_a_run_as_long_as_its_opener() {
        let code = |t: &str| spans(t).into_iter().filter(|s| s.code).map(|s| s.text).collect::<Vec<_>>();
        assert_eq!(code("`a``b` after"), vec!["a``b"]);
        assert_eq!(texts("`a``b` after"), "a``b after");
        assert_eq!(code("``a`b`` and `c`"), vec!["a`b", "c"]);
        // No run as long: the opener is text
        assert_eq!(texts("`a``b"), "`a``b");
    }

    /// A heading's closing run of `#`s goes only when a space comes before it: `# C#` keeps its
    /// `#` (2026-12-03: every trailing `#` was taken off).
    #[test]
    fn a_headings_closing_hashes_go_only_after_a_space() {
        let heading = |t: &str| spans(t).into_iter().find(|s| s.heading.is_some()).map(|s| s.text);
        assert_eq!(heading("# C#").as_deref(), Some("C#"));
        assert_eq!(heading("# Title ###").as_deref(), Some("Title"));
        assert_eq!(heading("## F# and C# ##").as_deref(), Some("F# and C#"));
    }

    /// Autolink candidates that never close on a `>` before a space or another `<` take work in
    /// step with the line (2026-12-03: each looked through the rest of the line for a space
    /// before the next `>`, so `<https://a` repeated took minutes).
    #[test]
    fn autolink_candidates_are_checked_in_one_pass_along_the_line() {
        let line = format!("{} >", "<https://a".repeat(20_000));
        SCANNED.with(|s| s.set(0));
        assert_eq!(texts(&line), line);
        assert!(SCANNED.with(|s| s.get()) <= 2 * line.len() + MOST_INLINE * 4, "{}", SCANNED.with(|s| s.get()));
        // Autolinks are still read, and one with a space or a `<` in it isn't one
        let link = |t: &str| spans(t).into_iter().find_map(|s| s.link);
        assert_eq!(link("see <https://example.com/a> here").as_deref(), Some("https://example.com/a"));
        assert_eq!(link("<https://a b>"), None);
        assert_eq!(link("<https://a<https://b>").as_deref(), Some("https://b"));
    }

    /// An escaped pipe in a table cell is the cell's text, its backslash gone (2026-12-03: it
    /// split the cell in two, keeping the backslash).
    #[test]
    fn an_escaped_pipe_in_a_table_cell_is_its_text() {
        assert_eq!(texts("| a \\| b | c |\n|---|---|\n| 1 | 2 \\| |"), "a | b \u{2502} c\n1 \u{2502} 2 |");
    }

    /// Links are clickable only with a scheme the host allows (https, http and mailto unless
    /// it says otherwise), and a relative one only against the host's base: an untrusted
    /// README's `file:`, `javascript:` or app handler links are shown as text, never handed to
    /// the app to open (2026-12-03: every destination was).
    #[test]
    fn links_are_clickable_only_with_a_scheme_the_host_allows() {
        let links = |rich: RichText| rich.spans.into_iter().filter_map(|s| s.link.map(|l| (s.text, l))).collect::<Vec<_>>();
        let text = "[web](https://example.com) [mail](mailto:a@example.com) [file](file:///etc/passwd) \
                    [js](javascript:alert(1)) [app](vscode://open) [UP](HTTPS://EXAMPLE.COM) [doc](docs/guide.md) [top](#top) <ftp://x>";
        assert_eq!(links(markdown(text)), [("web".into(), "https://example.com".to_string()), ("mail".into(), "mailto:a@example.com".into()), ("UP".into(), "HTTPS://EXAMPLE.COM".into())]);
        // Refused links keep their text
        let shown = markdown(text).plain_text();
        assert!(shown.contains("file js app UP doc top"), "{shown}");
        // The host's base for relative links, and its own schemes
        let opts = MarkdownLinks { base: Some("https://example.com/repo/README.md"), schemes: &["https"] };
        assert_eq!(
            links(markdown_with(text, &opts)),
            [("web".into(), "https://example.com".to_string()), ("UP".into(), "HTTPS://EXAMPLE.COM".into()), ("doc".into(), "https://example.com/repo/docs/guide.md".into()), ("top".into(), "https://example.com/repo/README.md#top".into())]
        );
        // A base of a scheme it doesn't allow makes nothing relative clickable
        let opts = MarkdownLinks { base: Some("file:///home/x/README.md"), schemes: &["https"] };
        assert!(links(markdown_with("[doc](docs/a.md)", &opts)).is_empty());
    }

    /// A code span keeps its spaces, as CommonMark reads them: one space each side is taken off
    /// only when both are there and the span isn't all spaces (2026-12-03: every space at either
    /// end went, and a span of spaces was emptied).
    #[test]
    fn a_code_span_keeps_its_spaces_as_commonmark_reads_them() {
        let code = |t: &str| spans(t).into_iter().filter(|s| s.code).map(|s| s.text).collect::<Vec<_>>();
        assert_eq!(code("`  a  `"), vec![" a "]);
        assert_eq!(code("`` `x` ``"), vec!["`x`"]);
        assert_eq!(code("` a`"), vec![" a"], "one side only: kept");
        assert_eq!(code("`   `"), vec!["   "], "all spaces: kept");
        assert_eq!(code("`a`"), vec!["a"]);
    }

    /// Relative links are joined to the base as a browser joins them (RFC 3986): a query alone
    /// keeps the base's path, a fragment its query too, and `.` and `..` are taken out
    /// (2026-12-03: `?view=raw` dropped the file's name).
    #[test]
    fn relative_links_are_joined_to_the_base_as_a_browser_joins_them() {
        let links = MarkdownLinks { base: Some("https://example.com/repo/README.md?ref=main"), schemes: &["https"] };
        for (rel, joined) in [
            ("?view=raw", "https://example.com/repo/README.md?view=raw"),
            ("#top", "https://example.com/repo/README.md?ref=main#top"),
            ("docs/a.md", "https://example.com/repo/docs/a.md"),
            ("./a/b.md?x#y", "https://example.com/repo/a/b.md?x#y"),
            ("../x.md", "https://example.com/x.md"),
            ("../../../x.md", "https://example.com/x.md"),
            ("/root", "https://example.com/root"),
            ("//cdn.example.com/a", "https://cdn.example.com/a"),
            ("a/./b/../c", "https://example.com/repo/a/c"),
            // (Empty: the base itself, its query kept: 2026-12-03, it was the base's folder)
            ("", "https://example.com/repo/README.md?ref=main"),
        ] {
            assert_eq!(links.resolve(rel).as_deref(), Some(joined), "{rel}");
        }
        let bare = MarkdownLinks { base: Some("https://example.com"), schemes: &["https"] };
        assert_eq!(bare.resolve("a.md").as_deref(), Some("https://example.com/a.md"));
    }

    /// A run of backticks the scan's window cuts off is never taken for one as long as the
    /// opener: it may go on past it (2026-12-03: the first of two at the window's end closed a
    /// one-backtick span).
    #[test]
    fn backticks_cut_off_at_the_scans_end_never_close_a_span() {
        let line = format!("`{}``x", "a".repeat(MOST_INLINE - 1));
        assert!(spans(&line).iter().all(|s| !s.code), "no code span");
        assert_eq!(texts(&line), line);
        // A run wholly inside it still closes
        let line = format!("`{}`x", "a".repeat(MOST_INLINE - 2));
        assert!(spans(&line).iter().any(|s| s.code));
    }

    /// A quote is read as blocks, its lines kept: a fenced example in it stays code, and its
    /// links stay text (2026-12-03: its lines were joined and read as one paragraph, so the
    /// example's link became one). Quotes in quotes are read only so deep, so a line of `>`s
    /// never runs out of stack.
    #[test]
    fn a_quote_is_read_as_blocks() {
        let s = spans("> ~~~\n> [docs](https://example.com)\n> ~~~\n> after **it**");
        assert!(s.iter().all(|s| s.link.is_none()), "{s:?}");
        assert!(s.iter().any(|s| s.code && s.text.contains("[docs](https://example.com)")), "still code");
        assert!(s.iter().any(|s| s.text == "it" && s.weight == Some(700) && s.italic), "quoted text is slanted, and read inline");
        assert_eq!(texts("> quoted\n> more"), "quoted more");
        let deep = format!("{} x", ">".repeat(100_000));
        assert!(texts(&deep).contains('x'));
    }

    /// Brackets in a code span aren't a link's: a label holding `` `[` `` is still the link's
    /// (2026-12-03: the code's `[` took the label's `]`, and the link was lost).
    #[test]
    fn brackets_in_code_spans_dont_pair_with_a_links() {
        let s = spans("[use `[`](https://example.com) here");
        let linked: Vec<_> = s.iter().filter(|s| s.link.as_deref() == Some("https://example.com")).map(|s| (s.text.as_str(), s.code)).collect();
        assert_eq!(linked, [("use ", false), ("[", true)]);
        assert_eq!(texts("[use `[`](https://example.com) here"), "use [ here");
        assert_eq!(texts("`]` and [a](https://example.com)"), "] and a");
    }

    /// A table's outer pipes may be left out, as GitHub reads tables; its header and the line
    /// under it have as many cells (2026-12-03: one without them was read as a paragraph).
    #[test]
    fn a_table_without_outer_pipes_is_a_table() {
        assert_eq!(texts("Name | Value\n--- | ---\nA | B\nC | D"), "Name \u{2502} Value\nA \u{2502} B\nC \u{2502} D");
        assert_eq!(texts("| Name | Value |\n|---|:---:|\n| A | B |"), "Name \u{2502} Value\nA \u{2502} B");
        // Cells not matching the header's, or no pipe at all: not a table
        assert_eq!(texts("a | b\n--- | --- | ---\nc | d"), "a | b --- | --- | --- c | d");
        assert_eq!(texts("Title\n---"), "Title");
    }

    /// A destination in angle brackets is what's between them, spaces and parentheses
    /// included (2026-12-03: its brackets went with it, so it was refused, or with a base taken
    /// for a path under it).
    #[test]
    fn a_destination_in_angle_brackets_is_what_they_hold() {
        let link = |rich: RichText| rich.spans.into_iter().find_map(|s| s.link);
        assert_eq!(link(markdown("[docs](<https://example.com/guide>)")).as_deref(), Some("https://example.com/guide"));
        assert_eq!(link(markdown("[docs](<https://example.com/a (b)> \"title\") after")).as_deref(), Some("https://example.com/a (b)"));
        assert_eq!(texts("[docs](<https://example.com/a (b)>) after"), "docs after");
        let base = MarkdownLinks { base: Some("https://example.com/repo/README.md"), schemes: &["https"] };
        assert_eq!(link(markdown_with("[docs](<https://example.com/guide>)", &base)).as_deref(), Some("https://example.com/guide"));
        assert_eq!(link(markdown_with("[docs](<guide.md>)", &base)).as_deref(), Some("https://example.com/repo/guide.md"));
    }

    /// A table ends where another block starts, a heading, fence, quote, list or rule, though
    /// it holds a pipe (2026-12-03: `## Read | Write` became a row).
    #[test]
    fn a_table_ends_where_another_block_starts() {
        let s = spans("a | b\n--- | ---\n1 | 2\n## Read | Write\n> q | r\n- x | y");
        let heading = s.iter().find(|s| s.heading.is_some()).expect("a heading");
        assert_eq!((heading.text.as_str(), heading.heading), ("Read | Write", Some(2)));
        assert_eq!(texts("a | b\n--- | ---\n1 | 2\n## Read | Write"), "a \u{2502} b\n1 \u{2502} 2\n\nRead | Write");
        assert!(s.iter().any(|s| s.italic && s.text.contains("q | r")), "the quote");
    }

    /// A heading keeps its inline marks: links, code and emphasis in it are read as in any
    /// text, and it's one heading, for a screen reader too (2026-12-03: it was its plain text).
    #[test]
    fn a_heading_keeps_its_links_code_and_emphasis() {
        let s = spans("## [API](https://example.com) and `code` *now*\nAfter");
        let heading: Vec<&RichSpan> = s.iter().filter(|s| s.heading == Some(2)).collect();
        assert!(heading.iter().any(|s| s.text == "API" && s.link.as_deref() == Some("https://example.com")), "{heading:?}");
        assert!(heading.iter().any(|s| s.text == "code" && s.code));
        assert!(heading.iter().any(|s| s.text == "now" && s.italic));
        assert_eq!(texts("## [API](https://example.com) and `code` *now*\nAfter"), "API and code now\nAfter");
        let mut h = crate::harness::Harness::new(|ui| {
            ui.rich_label(&markdown("# One\n## [API](https://example.com) and `code`\nText"));
        });
        h.step();
        let headings: Vec<(String, Option<u32>)> = h.all(crate::access::Role::Heading).into_iter().map(|n| (n.label, n.level)).collect();
        assert_eq!(headings, [("One".to_string(), Some(1)), ("API and code".to_string(), Some(2))]);
    }

    /// Openers that never close, links that never close, and nested marks take work in step
    /// with the text, a few readings of it, however many there are (2026-12-03: each opener
    /// looked through the next 4 KB for its closer, about 5 s a megabyte).
    #[test]
    fn marks_and_links_that_never_close_take_a_few_readings_of_the_text() {
        // (`SCANNED` counts what's read beyond a reading or two of the text: what an opener
        // looking ahead for its closer read)
        for line in ["*a ".repeat(100_000), "*_a ".repeat(75_000), "[a](".repeat(75_000), format!("{}x", "*_~".repeat(50_000))] {
            SCANNED.with(|s| s.set(0));
            let shown = texts(&line);
            if !line.contains('~') {
                assert_eq!(shown, line.trim_end(), "shown as written");
            }
            let read = SCANNED.with(|s| s.get());
            assert!(read <= 40 * line.len(), "{read} bytes read for {}", line.len());
        }
    }

    /// An image in a link's label is read, as a README's badges are: the link's text is the
    /// image's alt text (2026-12-03: it was the image's markdown).
    #[test]
    fn an_image_in_a_links_label_is_read() {
        let s = spans("[![Build](https://ci.example.com/badge.svg)](https://ci.example.com) ok");
        let linked: Vec<(&str, bool)> = s.iter().filter(|s| s.link.as_deref() == Some("https://ci.example.com")).map(|s| (s.text.as_str(), s.italic)).collect();
        assert_eq!(linked, [("Build", true)]);
        // A link in a label still isn't one
        assert!(spans("[a [b](https://b.com) c](https://a.com)").iter().all(|s| s.link.as_deref() != Some("https://b.com")));
    }

    /// An emphasis mark in a code span or a link isn't a closer for emphasis outside it, as
    /// CommonMark reads code spans and links first (2026-12-03: `*.md` in code closed the
    /// italic before it, breaking the code span up).
    #[test]
    fn emphasis_never_closes_inside_code_or_a_link() {
        let s = spans("*Matches `*.md` files* after");
        assert!(s.iter().any(|s| s.code && s.text == "*.md"), "{s:?}");
        assert!(s.iter().any(|s| s.italic && s.text.contains("files")));
        assert_eq!(texts("*Matches `*.md` files* after"), "Matches *.md files after");
        let s = spans("**Run `a**b` now** after");
        assert!(s.iter().any(|s| s.code && s.text == "a**b"), "{s:?}");
        assert_eq!(texts("**Run `a**b` now** after"), "Run a**b now after");
        let s = spans("*see [x](https://a.com/*b) here*");
        assert!(s.iter().any(|s| s.text == "x" && s.link.as_deref() == Some("https://a.com/*b") && s.italic), "{s:?}");
        assert_eq!(texts("*see [x](https://a.com/*b) here*"), "see x here");
    }

    /// A fence in a list item is a code block of what it holds, its fence lines not shown, as
    /// install steps are written (2026-12-03: read as indented code, fences and all).
    #[test]
    fn a_fence_in_a_list_item_is_a_code_block() {
        let s = spans("1. Step\n\n    ```bash\n    cmd --flag\n    ```\n2. Next");
        let code: Vec<&str> = s.iter().filter(|s| s.code).map(|s| s.text.as_str()).collect();
        assert_eq!(code.concat().trim_end(), "cmd --flag", "{s:?}");
        assert!(!texts("1. Step\n\n    ```bash\n    cmd\n    ```").contains("```"));
    }

    /// Indents count columns, a tab to the next multiple of four, as CommonMark counts them: a
    /// tab-indented line is code (2026-12-03: counted in bytes, it was a paragraph). And a
    /// table may follow a paragraph's line straight after.
    #[test]
    fn tabs_indent_code_and_a_table_may_follow_a_paragraph() {
        let s = spans("\tindented code\n\t\tdeeper");
        assert!(s.iter().all(|s| s.code || s.text == "\n"), "{s:?}");
        assert_eq!(texts("\tindented code\n\t\tdeeper"), "indented code\n\tdeeper");
        assert_eq!(texts("Intro\n| a | b |\n|---|---|\n| 1 | 2 |"), "Intro\n\na \u{2502} b\n1 \u{2502} 2");
    }

    /// A fence under a list item that's never closed ends with the item: a line less indented
    /// than the item's text is read as what it is (2026-12-03: the code took the next item and
    /// everything after it).
    #[test]
    fn a_fence_left_open_in_a_list_item_ends_with_the_item() {
        let s = spans("- Step\n\n  ```\n  cmd\n- Next\n\n# After");
        let code: Vec<&str> = s.iter().filter(|s| s.code).map(|s| s.text.as_str()).collect();
        assert_eq!(code, vec!["cmd"], "{s:?}");
        assert!(texts("- Step\n\n  ```\n  cmd\n- Next\n\n# After").contains("Next"));
        assert!(s.iter().any(|s| s.heading.is_some() && s.text == "After"), "{s:?}");
    }

    /// An autolink is read before emphasis: a `*` in its address is the address's, and
    /// emphasis round it closes after it (2026-12-03: the `*` closed the emphasis, and the
    /// autolink wasn't read).
    #[test]
    fn emphasis_never_closes_inside_an_autolink() {
        let s = spans("*see <https://example.com/a*b> here*");
        let link = s.iter().find(|s| s.link.is_some()).expect("the autolink");
        assert_eq!((link.text.as_str(), link.link.as_deref(), link.italic), ("https://example.com/a*b", Some("https://example.com/a*b"), true));
        assert!(s.iter().find(|s| s.text.contains("here")).unwrap().italic, "{s:?}");
    }

    /// A backslash in code is the code's: the backtick after it closes the span; a backtick
    /// escaped outside code opens nothing (2026-12-03: `path\` never closed).
    #[test]
    fn a_backslash_before_a_closing_backtick_is_the_codes() {
        let s = spans("Use `path\\` next");
        assert_eq!(s.iter().filter(|s| s.code).map(|s| s.text.as_str()).collect::<Vec<_>>(), vec!["path\\"], "{s:?}");
        assert_eq!(texts("Use `path\\` next"), "Use path\\ next");
        assert!(spans("a \\`b` c").iter().all(|s| !s.code), "an escaped backtick opens nothing");
        let s = spans("a \\``b` c");
        assert_eq!(s.iter().filter(|s| s.code).map(|s| s.text.as_str()).collect::<Vec<_>>(), vec!["b"], "the rest of an escaped run opens");
    }

    /// A link's title in quotes or parentheses may hold parentheses: the link closes after it
    /// (2026-12-03: the first `)` closed it, and `")` was left shown).
    #[test]
    fn a_links_title_may_hold_parentheses() {
        for md in ["[docs](<https://example.com> \"API (v2)\")", "[docs](https://example.com \"API (v2)\")", "[docs](https://example.com \"a ) b\")", "[docs](https://example.com (API v2))"] {
            let s = spans(md);
            assert_eq!(texts(md), "docs", "{md}");
            assert_eq!(s.iter().find_map(|s| s.link.clone()).as_deref(), Some("https://example.com"), "{md}");
        }
        assert_eq!(texts("[docs](https://example.com junk)"), "[docs](https://example.com junk)", "not a title: not a link");
    }

    /// A link's address is read up to an ASCII space, and a title after it may hold a `(` it
    /// doesn't close (2026-12-03: a non-breaking space before the address panicked; and the
    /// `(` paired with the link's `)`, so it wasn't a link).
    #[test]
    fn link_addresses_end_at_ascii_spaces_and_titles_hold_any_parentheses() {
        assert_eq!(texts("[x](\u{a0}a)"), "x", "a non-breaking space is the address's");
        assert_eq!(spans("[x](https://a.dev/\u{a0}b)").iter().find_map(|s| s.link.clone()).as_deref(), Some("https://a.dev/\u{a0}b"));
        for md in ["[docs](https://example.com \"API (draft\")", "[docs](https://example.com 'a ( b')", "[docs](https://example.com/f(x) \"t\")"] {
            assert_eq!(texts(md), "docs", "{md}");
        }
        assert_eq!(spans("[docs](https://example.com/f(x))").iter().find_map(|s| s.link.clone()).as_deref(), Some("https://example.com/f(x)"));
        assert_eq!(texts("[a](b(c)"), "[a](b(c)", "parentheses left open: no link");
    }

    /// Emphasis never closes in a link holding a code span, past the code (2026-12-03: the
    /// ranges no emphasis closes in were out of order by their ends, and the `*` after the code
    /// closed the emphasis, breaking the link).
    #[test]
    fn emphasis_never_closes_in_a_link_past_its_code() {
        let s = spans("*see [x](https://a.com/`x`*b) here*");
        let link = s.iter().find(|s| s.link.is_some()).expect("the link");
        assert_eq!((link.text.as_str(), link.link.as_deref(), link.italic), ("x", Some("https://a.com/`x`*b"), true), "{s:?}");
        assert!(s.iter().find(|s| s.text.contains("here")).unwrap().italic, "{s:?}");
    }

    /// After a nested item, a fence under its parent is the parent's, and one left open ends
    /// with the parent (2026-12-03: the nested item's end forgot the parent, and the fence
    /// took the next item and everything after it).
    #[test]
    fn a_fence_under_a_parent_item_after_a_nested_one_is_the_parents() {
        let md = "- Parent\n  - Child\n\n  ```\n  cmd\n- Next\n\n# After";
        let s = spans(md);
        assert_eq!(s.iter().filter(|s| s.code).map(|s| s.text.as_str()).collect::<Vec<_>>(), vec!["cmd"], "{s:?}");
        assert!(texts(md).contains("Next"));
        assert!(s.iter().any(|s| s.heading.is_some() && s.text == "After"), "{s:?}");
    }

    /// Markdown read into blocks: headings with their level, a quote as blocks of its own (its
    /// text not slanted, as the app draws it), and the rest as text blocks; links checked in all.
    #[test]
    fn markdown_is_read_into_headings_quotes_and_text_blocks() {
        let blocks = markdown_blocks("### Results\n\nText\n> **Update**: `tool` failed\n> [x](javascript:alert)\nAfter", &MarkdownOptions::default());
        let MarkdownBlock::Heading { level, text } = &blocks[0] else { panic!("{blocks:?}") };
        assert_eq!((*level, text.plain_text().as_str()), (3, "Results"));
        assert!(text.spans.iter().all(|s| s.heading == Some(3)));
        assert!(matches!(&blocks[1], MarkdownBlock::Text(t) if t.plain_text() == "Text"), "{blocks:?}");
        let MarkdownBlock::Quote(inner) = &blocks[2] else { panic!("{blocks:?}") };
        let MarkdownBlock::Text(quoted) = &inner[0] else { panic!("{inner:?}") };
        assert_eq!(quoted.plain_text(), "Update: tool failed x");
        assert!(quoted.spans.iter().any(|s| s.code && s.text == "tool") && quoted.spans.iter().all(|s| !s.italic));
        assert!(quoted.spans.iter().all(|s| s.link.is_none()), "a link the options don't allow is text");
        assert!(matches!(&blocks[3], MarkdownBlock::Text(t) if t.plain_text() == "After"), "{blocks:?}");
    }

    /// A paragraph's lines are joined (CommonMark), kept on lines of their own, or each a
    /// paragraph (Web UI), as the options say.
    #[test]
    fn a_paragraphs_lines_are_read_as_the_options_say() {
        let md = "**Linux**: fine\n**Windows**: failed";
        let with = |line_breaks| MarkdownOptions { line_breaks, ..Default::default() };
        assert_eq!(markdown_with_options(md, &with(LineBreaks::Joined)).plain_text(), "Linux: fine Windows: failed");
        assert_eq!(markdown_with_options(md, &with(LineBreaks::Kept)).plain_text(), "Linux: fine\nWindows: failed");
        assert_eq!(markdown_with_options(md, &with(LineBreaks::Paragraphs)).plain_text(), "Linux: fine\n\nWindows: failed");
        let blocks = markdown_blocks(md, &with(LineBreaks::Paragraphs));
        let texts: Vec<String> = blocks.iter().map(|b| match b {
            MarkdownBlock::Text(t) => t.plain_text(),
            other => panic!("{other:?}"),
        }).collect();
        assert_eq!(texts, ["Linux: fine", "Windows: failed"]);
        assert_eq!(markdown_blocks(md, &with(LineBreaks::Kept)).len(), 1);
    }

    /// A table is read into a table block: its header's cells, each column's alignment, and its
    /// rows' cells, each read inline (code, emphasis and escaped pipes kept).
    #[test]
    fn a_table_is_read_into_its_header_alignment_and_rows() {
        let md = "Before\n\n| Part | Is | For `PROJ-123` |\n|:---|:-:|--:|\n| `{key}` | **the key** | PROJ\\|123 |\n| `{summary}` | words |\n\nAfter";
        let blocks = markdown_blocks(md, &MarkdownOptions::default());
        let MarkdownBlock::Table { header, align, rows } = &blocks[1] else { panic!("{blocks:?}") };
        assert_eq!(header.iter().map(RichText::plain_text).collect::<Vec<_>>(), ["Part", "Is", "For PROJ-123"]);
        assert!(header[2].spans.iter().any(|s| s.code && s.text == "PROJ-123"));
        assert_eq!(align, &[ColumnAlign::Left, ColumnAlign::Center, ColumnAlign::Right]);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].iter().map(RichText::plain_text).collect::<Vec<_>>(), ["{key}", "the key", "PROJ|123"]);
        assert!(rows[0][0].spans.iter().all(|s| s.code) && rows[0][1].spans.iter().all(|s| s.weight == Some(700)));
        assert_eq!(rows[1].len(), 2, "a row keeps the cells it has");
        assert!(matches!(&blocks[2], MarkdownBlock::Text(t) if t.plain_text() == "After"));
        assert_eq!(texts("| a | b |\n|---|---|\n| 1 | 2 |"), "a \u{2502} b\n1 \u{2502} 2", "as one rich text, a row to a line");
    }
}
