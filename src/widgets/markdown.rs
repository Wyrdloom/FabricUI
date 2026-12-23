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
//! - **HTML:** comments (`<!-- ... -->`) are left out, and tags show only the text between them
//!   (`<br>` a line break, `<img>` its `alt` text), as GitHub draws them: never as the tags.
//! - **Front matter** (`---` lines round `key: value`s at a file's start), when
//!   `MarkdownOptions::front_matter` says so, is a block of its own, not text.
//!
//! What else isn't read is shown as written, so nothing is lost.
//! Links are clickable only as `MarkdownLinks` allows (web and mail links, by default): others
//! are shown as their text.
//!
//! `markdown_with_options` reads a paragraph's lines as `LineBreaks` says (joined, kept, or each
//! a paragraph), and `markdown_blocks` reads it into blocks (headings, paragraphs, quotes, code,
//! lists, tables, rules), which `Ui::markdown_view` draws as GitHub's rendered markdown reads.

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

/// How markdown is read: which links are clickable, how a paragraph's lines are read, and
/// whether a file's front matter (`---` lines round `key: value`s, at its very start) is read as
/// such, as GitHub reads a file's, rather than as a rule and a heading.
#[derive(Clone, Copy, Debug, Default)]
pub struct MarkdownOptions<'a> {
    pub links: MarkdownLinks<'a>,
    pub line_breaks: LineBreaks,
    pub front_matter: bool,
}

/// `text` as markdown, read into rich text as `options` say.
pub fn markdown_with_options(text: &str, options: &MarkdownOptions) -> RichText {
    flatten(markdown_blocks(text, options), 0)
}

/// A block of markdown read by `markdown_blocks`, for drawing each block as it is
/// (`Ui::markdown_view`): quotes beside a bar, code in a box, lists with their markers beside
/// their items, its own space between blocks.
#[derive(Clone, Debug, PartialEq)]
pub enum MarkdownBlock {
    /// A heading of `level` (1 to 6), its spans marked as that heading.
    Heading { level: u32, text: RichText },
    /// A paragraph.
    Text(RichText),
    /// A quote, read as blocks of its own.
    Quote(Vec<MarkdownBlock>),
    /// A GitHub alert: a quote whose first line is `[!NOTE]`, `[!TIP]`, `[!IMPORTANT]`,
    /// `[!WARNING]` or `[!CAUTION]`, and the blocks after it.
    Alert { kind: AlertKind, blocks: Vec<MarkdownBlock> },
    /// A table (GitHub's): its header's cells, each column's alignment, and its rows' cells (as
    /// many as each row has, which may be more or fewer than the header's).
    Table { header: Vec<RichText>, align: Vec<ColumnAlign>, rows: Vec<Vec<RichText>> },
    /// A code block, fenced or indented: the language its fence names (its info string's first
    /// word, as written; "" for none), its title (Web UI's ```` ```pwsh:Deploy the site ````: the
    /// rest of the info string after the language's `:`; "" for none), and its lines.
    Code { language: String, title: String, code: String },
    /// A list: numbered from `start`, or bulleted when None; `tight` when no blank line parts
    /// its items or their blocks (drawn closer together); and its items.
    List { start: Option<u64>, tight: bool, items: Vec<ListItem> },
    /// A rule across (`---`).
    Rule,
    /// A file's front matter (`MarkdownOptions::front_matter`): its `key: value` lines, each
    /// value without its quotes.
    FrontMatter(Vec<(String, String)>),
}

/// A GitHub alert's kind, as its `[!KIND]` line names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlertKind {
    Note,
    Tip,
    Important,
    Warning,
    Caution,
}

impl AlertKind {
    /// The kind a quote's first line names (`[!NOTE]`, any case), if it names one.
    pub fn from_line(line: &str) -> Option<AlertKind> {
        let name = line.trim().strip_prefix("[!")?.strip_suffix(']')?;
        Some(match name.to_ascii_uppercase().as_str() {
            "NOTE" => AlertKind::Note,
            "TIP" => AlertKind::Tip,
            "IMPORTANT" => AlertKind::Important,
            "WARNING" => AlertKind::Warning,
            "CAUTION" => AlertKind::Caution,
            _ => return None,
        })
    }

    /// Its title, as GitHub shows it.
    pub fn title(self) -> &'static str {
        match self {
            AlertKind::Note => "Note",
            AlertKind::Tip => "Tip",
            AlertKind::Important => "Important",
            AlertKind::Warning => "Warning",
            AlertKind::Caution => "Caution",
        }
    }

    /// The theme's colour it's drawn in (`Theme::named_color`), as GitHub's are blue, green,
    /// purple, yellow and red.
    pub fn color_name(self) -> &'static str {
        match self {
            AlertKind::Note => "info",
            AlertKind::Tip => "success",
            AlertKind::Important => "secondary",
            AlertKind::Warning => "warning",
            AlertKind::Caution => "danger",
        }
    }
}

/// A list's item: whether it's a task and done (`- [x]`), and what it holds.
#[derive(Clone, Debug, PartialEq)]
pub struct ListItem {
    pub task: Option<bool>,
    pub blocks: Vec<MarkdownBlock>,
}

impl MarkdownBlock {
    /// Its text, as read aloud: a heading's or paragraph's, a quote's, a table's cells, a code
    /// block's lines, a list's items (a front matter's lines; a rule has none).
    pub fn plain_text(&self) -> String {
        let all = |blocks: &[MarkdownBlock]| blocks.iter().map(MarkdownBlock::plain_text).collect::<Vec<_>>().join("\n");
        match self {
            MarkdownBlock::Heading { text, .. } | MarkdownBlock::Text(text) => text.plain_text(),
            MarkdownBlock::Quote(inner) => all(inner),
            MarkdownBlock::Alert { kind, blocks } => format!("{}\n{}", kind.title(), all(blocks)),
            MarkdownBlock::Table { header, rows, .. } => std::iter::once(header).chain(rows).map(|row| row.iter().map(RichText::plain_text).collect::<Vec<_>>().join(" ")).collect::<Vec<_>>().join("\n"),
            MarkdownBlock::Code { code, .. } => code.clone(),
            MarkdownBlock::List { items, .. } => items.iter().map(|item| all(&item.blocks)).collect::<Vec<_>>().join("\n"),
            MarkdownBlock::Rule => String::new(),
            MarkdownBlock::FrontMatter(fields) => fields.iter().map(|(k, v)| format!("{k}: {v}")).collect::<Vec<_>>().join("\n"),
        }
    }
}

/// Whether each of `blocks`' tasks (`- [x]`) is done, in the order they're read: an item before
/// those in it, tasks in quotes and alerts too.
pub fn task_states(blocks: &[MarkdownBlock]) -> Vec<bool> {
    fn add(blocks: &[MarkdownBlock], out: &mut Vec<bool>) {
        for block in blocks {
            match block {
                MarkdownBlock::Quote(inner) | MarkdownBlock::Alert { blocks: inner, .. } => add(inner, out),
                MarkdownBlock::List { items, .. } => {
                    for item in items {
                        out.extend(item.task);
                        add(&item.blocks, out);
                    }
                }
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    add(blocks, &mut out);
    out
}

/// `text`, markdown read as `options` say, with its task number `task` (from 0, as
/// `MarkdownResponse::toggled` says it) ticked, or unticked: only that box's mark changes. None
/// when it has no such task.
pub fn toggle_task(text: &str, options: &MarkdownOptions, task: usize) -> Option<String> {
    toggle_task_read(text, task, |text| task_states(&markdown_blocks(text, options)))
}

/// `toggle_task` for text an app reads its own way (markdown within a format of its own):
/// `read` gives the state of each task in a text, in the order they're numbered. The mark is
/// found by reading the text with marks changed, so what only looks like a task (in code, say)
/// is never changed; a text is read in step with the logarithm of how many marks it holds.
pub fn toggle_task_read(text: &str, task: usize, read: impl Fn(&str) -> Vec<bool>) -> Option<String> {
    let states = read(text);
    let was = *states.get(task)?;
    // Each `[ ]` and `[x]` that could be a task's: the byte in its brackets
    let bytes = text.as_bytes();
    let marks: Vec<usize> = bytes.windows(4).enumerate().filter(|(_, w)| w[0] == b'[' && matches!(w[1], b' ' | b'x' | b'X') && w[2] == b']' && w[3] == b' ').map(|(at, _)| at + 1).collect();
    let flipped = |marks: &[usize]| {
        let mut out = bytes.to_vec();
        for at in marks {
            out[*at] = if out[*at] == b' ' { b'x' } else { b' ' };
        }
        // (One ASCII byte for another: still UTF-8)
        String::from_utf8(out).unwrap_or_default()
    };
    // The first mark that, changed with all before it, changes the task
    let (mut low, mut high) = (0, marks.len());
    while low < high {
        let middle = (low + high) / 2;
        if read(&flipped(&marks[..=middle])).get(task) == Some(&!was) {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    // Changed alone, it changes that task and no other
    let changed = flipped(&[*marks.get(low)?]);
    let mut wanted = states;
    wanted[task] = !was;
    (read(&changed) == wanted).then_some(changed)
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
    let (fields, body) = match options.front_matter.then(|| front_matter(text)).flatten() {
        Some((fields, body)) => (Some(fields), body),
        None => (None, text),
    };
    let mut blocks = read_at(body, 0, options.line_breaks);
    if let Some(fields) = fields {
        blocks.insert(0, MarkdownBlock::FrontMatter(fields));
    }
    resolve_links(&mut blocks, &options.links);
    blocks
}

/// Front matter at the very start of `text`: a `---` line, `key: value` lines, and a `---` (or
/// `...`) line; its fields (values without their quotes) and what follows it. None when it has
/// none, or it never closes.
fn front_matter(text: &str) -> Option<(Vec<(String, String)>, &str)> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.split_inclusive('\n');
    if lines.next()?.trim_end() != "---" {
        return None;
    }
    let mut at = text.find('\n')? + 1;
    let mut fields: Vec<(String, String)> = Vec::new();
    for line in lines {
        at += line.len();
        let t = line.trim_end();
        if t == "---" || t == "..." {
            return Some((fields, &text[at..]));
        }
        if let Some((key, value)) = t.split_once(':').filter(|(k, _)| !k.trim().is_empty() && !k.starts_with([' ', '\t'])) {
            let value = value.trim();
            let value = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')).or_else(|| value.strip_prefix('\'').and_then(|v| v.strip_suffix('\''))).unwrap_or(value);
            fields.push((key.trim().to_string(), value.replace("\\\"", "\"")));
        } else if let Some((_, last)) = fields.last_mut().filter(|_| line.starts_with([' ', '\t'])) {
            // (A value run on, or a list's items under its key)
            if !last.is_empty() {
                last.push(' ');
            }
            last.push_str(t.trim().trim_start_matches("- "));
        }
    }
    None
}

fn resolve_links(blocks: &mut [MarkdownBlock], links: &MarkdownLinks) {
    let resolve = |rich: &mut RichText| {
        for span in &mut rich.spans {
            span.link = span.link.take().and_then(|url| links.resolve(&url));
        }
    };
    for block in blocks {
        match block {
            MarkdownBlock::Heading { text, .. } | MarkdownBlock::Text(text) => resolve(text),
            MarkdownBlock::Quote(inner) | MarkdownBlock::Alert { blocks: inner, .. } => resolve_links(inner, links),
            MarkdownBlock::Table { header, rows, .. } => header.iter_mut().chain(rows.iter_mut().flatten()).for_each(resolve),
            MarkdownBlock::List { items, .. } => {
                for item in items {
                    resolve_links(&mut item.blocks, links);
                }
            }
            MarkdownBlock::Code { .. } | MarkdownBlock::Rule | MarkdownBlock::FrontMatter(_) => {}
        }
    }
}

/// Blocks as one rich text, `depth` lists deep: a blank line between blocks (a line between
/// lists side by side), a heading on a line of its own, a quote's text slanted, a code block's
/// lines as code, a list's items each on a line with its marker, indented two spaces a level.
fn flatten(blocks: Vec<MarkdownBlock>, depth: usize) -> RichText {
    let mut rich = RichText::new();
    let mut started = false;
    let mut after_list = false;
    for block in blocks {
        let list = matches!(block, MarkdownBlock::List { .. });
        if started {
            rich = if list && after_list { rich.newline() } else { rich.paragraph() };
        }
        after_list = list;
        match block {
            MarkdownBlock::Heading { level, text } => {
                rich = rich.heading_spans(text.spans, level);
                // (heading_spans puts what follows on its next line)
                started = false;
                after_list = false;
            }
            MarkdownBlock::Text(text) => {
                for span in text.spans {
                    rich = rich.span(span);
                }
                started = true;
            }
            MarkdownBlock::Alert { kind, blocks } => {
                rich = rich.bold(kind.title()).newline();
                for span in flatten(blocks, depth).spans {
                    rich = rich.span(span);
                }
                started = true;
            }
            MarkdownBlock::Quote(inner) => {
                for mut span in flatten(inner, depth).spans {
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
            MarkdownBlock::Code { code, .. } => {
                for (k, line) in code.split('\n').enumerate() {
                    if k > 0 {
                        rich = rich.newline();
                    }
                    rich = rich.code(if line.is_empty() { " " } else { line });
                }
                started = true;
            }
            MarkdownBlock::List { start, items, .. } => {
                for (k, item) in items.into_iter().enumerate() {
                    if k > 0 {
                        rich = rich.newline();
                    }
                    let marker = match (item.task, start) {
                        (Some(true), _) => "\u{2611}".to_string(),
                        (Some(false), _) => "\u{2610}".to_string(),
                        (None, Some(n)) => format!("{}.", n.saturating_add(k as u64)),
                        (None, None) => "\u{2022}".to_string(),
                    };
                    rich = rich.text(format!("{}{marker} ", "  ".repeat(depth)));
                    // (Its first paragraph beside the marker, and what follows on lines of their own)
                    for (b, inner) in item.blocks.into_iter().enumerate() {
                        let nested = matches!(inner, MarkdownBlock::List { .. });
                        if b > 0 {
                            rich = rich.newline();
                            if !nested {
                                rich = rich.text("  ".repeat(depth + 1));
                            }
                        }
                        for span in flatten(vec![inner], depth + 1).spans {
                            rich = rich.span(span);
                        }
                    }
                }
                started = true;
            }
            MarkdownBlock::Rule => {
                rich = rich.text("\u{2500}".repeat(24));
                started = true;
            }
            MarkdownBlock::FrontMatter(_) => {}
        }
    }
    rich
}

/// How deep quotes and list items in each other are read as blocks: deeper, what they hold is
/// its text.
const MOST_QUOTED: usize = 32;

/// `text` read into blocks, `depth` quotes or list items deep.
fn read_at(text: &str, depth: usize, breaks: LineBreaks) -> Vec<MarkdownBlock> {
    let mut out = Blocks { blocks: Vec::new(), breaks };
    let lines: Vec<&str> = text.lines().collect();
    let mut i = 0;
    let mut paragraph: Vec<&str> = Vec::new();
    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim_start();
        // (In columns, a tab to the next multiple of four, as CommonMark counts: 2026-12-03, a
        // tab-indented line counted one and was a paragraph)
        let indent = columns(line);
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
            let (language, title) = fence_info(&trimmed[len * mark.len_utf8()..]);
            let mut code = Vec::new();
            i += 1;
            while i < lines.len() && !closes(lines[i], mark, len) {
                code.push(strip_columns(lines[i], indent));
                i += 1;
            }
            out.code_block(language, title, &code);
            i += 1;
            continue;
        }
        if indent >= 4 && paragraph.is_empty() {
            let mut code = Vec::new();
            while i < lines.len() && (lines[i].trim().is_empty() || columns(lines[i]) >= 4) {
                code.push(strip_columns(lines[i], 4));
                i += 1;
            }
            while code.last().is_some_and(|l| l.trim().is_empty()) {
                code.pop();
            }
            out.code_block(String::new(), String::new(), &code);
            continue;
        }
        // HTML: a comment is left out, whatever lines it takes (`<!-- segment -->`), and a block of
        // tags shows only the text between them (an app's own elements, `<app-files>`, show
        // nothing), never as the tags written (2026-12-07: they were shown as written)
        if let Some(comment) = trimmed.strip_prefix("<!--") {
            out.paragraph(&mut paragraph);
            let mut rest = comment;
            loop {
                if let Some(end) = rest.find("-->") {
                    let after = rest[end + 3..].trim();
                    i += 1;
                    if !after.is_empty() {
                        paragraph.push(after);
                    }
                    break;
                }
                i += 1;
                match lines.get(i) {
                    Some(next) => rest = next,
                    None => break,
                }
            }
            continue;
        }
        if html_block_start(trimmed) {
            out.paragraph(&mut paragraph);
            let mut html = Vec::new();
            while i < lines.len() && !lines[i].trim().is_empty() {
                html.push(lines[i].trim());
                i += 1;
            }
            // (Its lines joined whatever `breaks` says: a tag may take several)
            out.html(&html.join(" "));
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
            out.blocks.push(MarkdownBlock::Rule);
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
            // A GitHub alert: its kind alone on the quote's first line
            if let Some(kind) = quoted.first().and_then(|first| AlertKind::from_line(first)) {
                let inner = if depth < MOST_QUOTED { read_at(&quoted[1..].join("\n"), depth + 1, breaks) } else { vec![MarkdownBlock::Text(RichText::new().text(quoted[1..].join("\n")))] };
                out.blocks.push(MarkdownBlock::Alert { kind, blocks: inner });
                continue;
            }
            let inner = if depth < MOST_QUOTED { read_at(&quoted.join("\n"), depth + 1, breaks) } else { vec![MarkdownBlock::Text(RichText::new().text(quoted.join("\n")))] };
            out.blocks.push(MarkdownBlock::Quote(inner));
            continue;
        }
        if list_item(trimmed).is_some() {
            out.paragraph(&mut paragraph);
            i = out.list(&lines, i, depth);
            continue;
        }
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
            continue;
        }
        paragraph.push(trimmed.trim_end());
        i += 1;
    }
    out.paragraph(&mut paragraph);
    out.blocks
}

/// The blocks being read, and how a paragraph's lines are read.
struct Blocks {
    blocks: Vec<MarkdownBlock>,
    breaks: LineBreaks,
}

impl Blocks {
    fn heading(&mut self, title: &str, level: u32) {
        // (Its inline marks kept: links, code and emphasis, 2026-12-03: it was its plain text)
        let text = RichText::new().heading_spans(inline_spans(title, Style::default()), level);
        self.blocks.push(MarkdownBlock::Heading { level: level.max(1), text });
    }

    /// A paragraph of `lines`, read as `breaks` says.
    fn paragraph(&mut self, lines: &mut Vec<&str>) {
        if lines.is_empty() {
            return;
        }
        match self.breaks {
            LineBreaks::Joined => self.text(&lines.join(" ")),
            LineBreaks::Kept => {
                let mut rich = RichText::new();
                for (k, line) in lines.iter().enumerate() {
                    if k > 0 {
                        rich = rich.newline();
                    }
                    rich = inline_spans(line, Style::default()).into_iter().fold(rich, RichText::span);
                }
                self.push_text(rich);
            }
            LineBreaks::Paragraphs => {
                for line in lines.iter() {
                    self.text(line);
                }
            }
        }
        lines.clear();
    }

    /// A paragraph of `text`, read inline.
    fn text(&mut self, text: &str) {
        let rich = inline_spans(text, Style::default()).into_iter().fold(RichText::new(), RichText::span);
        self.push_text(rich);
    }

    /// A paragraph, unless it shows nothing (tags alone).
    fn push_text(&mut self, mut rich: RichText) {
        // (Spaces round it, as a tag's line leaves, aren't shown)
        if let Some(first) = rich.spans.first_mut().filter(|s| !s.code) {
            first.text = first.text.trim_start().to_string();
        }
        if let Some(last) = rich.spans.last_mut().filter(|s| !s.code) {
            last.text = last.text.trim_end().to_string();
        }
        rich.spans.retain(|s| !s.text.is_empty());
        if rich.spans.iter().any(|s| s.code || !s.text.trim().is_empty()) {
            self.blocks.push(MarkdownBlock::Text(rich));
        }
    }

    /// A block of HTML: the text between its tags, as one paragraph (none when it has none).
    fn html(&mut self, html: &str) {
        self.text(html);
    }

    fn code_block(&mut self, language: String, title: String, lines: &[String]) {
        self.blocks.push(MarkdownBlock::Code { language, title, code: lines.join("\n") });
    }

    /// The list whose first item is `lines[from]`: its items, each what's indented past its
    /// marker under it (and a paragraph's lines that run on lazily), read as blocks of their own
    /// (so a list in it is a list, and a fence code), and the items after it of the same kind
    /// (numbered or not). Where it ends.
    fn list(&mut self, lines: &[&str], from: usize, depth: usize) -> usize {
        let first = lines[from].trim_start();
        let numbered = |line: &str| line.starts_with(|c: char| c.is_ascii_digit());
        let ordered = numbered(first);
        let start = ordered.then(|| first.bytes().take_while(u8::is_ascii_digit).fold(0u64, |n, d| n.saturating_mul(10).saturating_add(u64::from(d - b'0'))));
        let mut items = Vec::new();
        let mut tight = true;
        let mut i = from;
        loop {
            let line = lines[i];
            let trimmed = line.trim_start();
            let Some((_, rest)) = list_item(trimmed) else { break };
            // (Its text starts after the marker and up to four spaces; more, and it's one space
            // then indented code)
            let spaces = columns(rest);
            let rest_cols = if rest.trim().is_empty() || spaces >= 4 { 0 } else { spaces };
            let content = columns(line) + (trimmed.len() - rest.len()) + rest_cols;
            let (task, rest) = match task_of(rest.trim_start()) {
                Some((done, rest)) => (Some(done), rest),
                None => (None, rest.trim_start()),
            };
            let mut held: Vec<String> = vec![rest.to_string()];
            let mut fence: Option<(char, usize)> = fence_of(rest.trim_start());
            let mut blanks = 0;
            i += 1;
            while i < lines.len() {
                let l = lines[i];
                if l.trim().is_empty() {
                    blanks += 1;
                    i += 1;
                    continue;
                }
                let inside = columns(l) >= content;
                // (A paragraph's line run on, less indented: still the item's, unless it starts
                // a block, or a fence in the item is open, 2026-12-03: one left open ends with
                // the item)
                let lazy = !inside && blanks == 0 && fence.is_none() && !starts_block(l.trim_start()) && !html_block_start(l.trim_start()) && held.last().is_some_and(|h| !h.trim().is_empty());
                if !inside && !lazy {
                    break;
                }
                // (Blank lines between its blocks, not in its code, make the list loose)
                if blanks > 0 && fence.is_none() {
                    tight = false;
                }
                held.extend(std::iter::repeat_n(String::new(), blanks));
                blanks = 0;
                let stripped = if inside { strip_columns(l, content) } else { l.trim_start().to_string() };
                let t = stripped.trim_start();
                match fence {
                    Some((mark, len)) if closes(&stripped, mark, len) => fence = None,
                    None => fence = fence_of(t).filter(|_| columns(&stripped) < 4),
                    _ => {}
                }
                held.push(stripped);
                i += 1;
            }
            let text = held.join("\n");
            let blocks = if depth < MOST_QUOTED { read_at(&text, depth + 1, self.breaks) } else { vec![MarkdownBlock::Text(RichText::new().text(text))] };
            items.push(ListItem { task, blocks });
            // The next item of the same kind, after blank lines, goes on the list
            let next = lines.get(i).map(|l| l.trim_start());
            if i < lines.len() && columns(lines[i]) < 4 && next.is_some_and(|n| list_item(n).is_some() && numbered(n) == ordered) {
                if blanks > 0 {
                    tight = false;
                }
                continue;
            }
            break;
        }
        self.blocks.push(MarkdownBlock::List { start, tight, items });
        i
    }
}

/// Whether `line` starts a block of HTML: a tag opening or closing (`<div`, `</p>`, `<br/>`),
/// its name followed by a space, `>`, `/>` or the line's end.
fn html_block_start(line: &str) -> bool {
    tag_name(line).is_some_and(|(_, after)| after.is_empty() || after.starts_with(|c: char| c.is_whitespace() || c == '>') || after.starts_with("/>"))
}

/// The name of the tag `text` starts with (`<div ...` or `</div>`), and what follows the name.
fn tag_name(text: &str) -> Option<(&str, &str)> {
    let rest = text.strip_prefix('<')?;
    let rest = rest.strip_prefix('/').unwrap_or(rest);
    if !rest.starts_with(|c: char| c.is_ascii_alphabetic()) {
        return None;
    }
    let n = rest.bytes().take_while(|c| c.is_ascii_alphanumeric() || *c == b'-').count();
    Some((&rest[..n], &rest[n..]))
}
/// A fence's info string read as its language (the first word, CommonMark's) and its title: Web UI writes
/// ```` ```pwsh:Deploy the site ````, the title after the language's `:`, spaces and all.
pub fn fence_info(info: &str) -> (String, String) {
    let info = info.trim();
    let first = info.split_whitespace().next().unwrap_or_default();
    match first.split_once(':') {
        Some((language, _)) if !language.is_empty() && !language.contains("://") => {
            let title = info[language.len() + 1..].trim().to_string();
            (language.to_string(), title)
        }
        _ => (first.to_string(), String::new()),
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

/// What an HTML tag in text shows: nothing, a line break (`<br>`), or an image's `alt` text.
#[derive(Clone, Debug)]
enum Tag {
    Hidden,
    Break,
    Image(String),
}

/// The value of attribute `name` in the tag `tag` (`alt="Logo"`, in either quotes).
fn attribute(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let mut from = 0;
    while let Some(found) = lower[from..].find(name) {
        let at = from + found;
        from = at + name.len();
        let before_ok = lower[..at].ends_with(|c: char| c.is_whitespace());
        let rest = lower[from..].trim_start();
        if !before_ok || !rest.starts_with('=') {
            continue;
        }
        let value = tag[tag.len() - rest.len() + 1..].trim_start();
        let quote = value.chars().next()?;
        return if quote == '"' || quote == '\'' {
            value[1..].find(quote).map(|end| value[1..1 + end].to_string())
        } else {
            Some(value.split(|c: char| c.is_whitespace() || c == '>').next().unwrap_or_default().to_string())
        };
    }
    None
}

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
    /// For a `<` starting an HTML tag or comment, where it ends (past its `>`) and what it shows.
    tags: std::collections::HashMap<usize, (usize, Tag)>,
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
        let mut tags = std::collections::HashMap::new();
        // Where each `-->` starts, in order (none until a comment opens)
        let mut comment_ends: Option<Vec<usize>> = None;
        let mut i = 0;
        while i < b.len() {
            if let Some(&(end, n)) = ticks.get(&i) {
                i = end + n;
                continue;
            }
            match b[i] {
                b'\\' => i += 2,
                // A comment, to its `-->` within the window, is left out. Where comments end is
                // found once for the text, when the first opens: each looking through its window
                // read it again, so a line of `<!--` that never close took seconds a megabyte
                b'<' if text[i..].starts_with("<!--") => {
                    let ends = comment_ends.get_or_insert_with(|| {
                        #[cfg(test)]
                        SCANNED.with(|s| s.set(s.get() + text.len()));
                        text.match_indices("-->").map(|(at, _)| at).collect()
                    });
                    let from = i + 4;
                    let close = ends.get(ends.partition_point(|&e| e < from)).copied();
                    match close.filter(|&e| e + 3 <= window_end(text, from)) {
                        Some(e) => {
                            let end = e + 3;
                            tags.insert(i, (end, Tag::Hidden));
                            taken.push((i, end));
                            i = end;
                        }
                        None => i += 4,
                    }
                }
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
                    } else if let Some((name, after)) = tag_name(&text[i..]).filter(|(_, after)| after.starts_with(|c: char| c.is_whitespace() || c == '>' || c == '/')) {
                        // An HTML tag, to its `>` (none of its own `<` before it, so each byte is
                        // read once along a line of them): it shows nothing, but a line break as
                        // one, and an image its `alt` text
                        let from = text.len() - after.len();
                        let close = text[from..].find(['>', '<']).map(|c| c + from);
                        #[cfg(test)]
                        SCANNED.with(|s| s.set(s.get() + close.unwrap_or(b.len()) - from));
                        match close.filter(|&c| b[c] == b'>') {
                            Some(c) => {
                                let tag = &text[i..=c];
                                let shown = match name.to_ascii_lowercase().as_str() {
                                    "br" if !tag.starts_with("</") => Tag::Break,
                                    "img" => attribute(tag, "alt").filter(|a| !a.trim().is_empty()).map_or(Tag::Hidden, Tag::Image),
                                    _ => Tag::Hidden,
                                };
                                tags.insert(i, (c + 1, shown));
                                taken.push((i, c + 1));
                                i = c + 1;
                            }
                            None => i = close.unwrap_or(b.len()),
                        }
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
            if let Some(&(end, _)) = tags.get(&i) {
                i = end;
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
        Inline { ticks, links, autolinks, tags, closers }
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
        // An HTML tag or comment: what it shows, if anything
        if let Some((end, tag)) = index.tags.get(&i) {
            flush(&mut plain, &mut spans);
            match tag {
                Tag::Hidden => {}
                Tag::Break => spans.push(style.span("\n")),
                Tag::Image(alt) => spans.push(Style { italic: true, ..style }.span(alt.clone())),
            }
            i = *end;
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

    /// A task is ticked and unticked where it's written, whatever is around it: marks in code, in
    /// a code span and in a paragraph are left alone, and nothing else in the text changes.
    #[test]
    fn a_task_is_ticked_where_it_is_written() {
        let text = "---\ntitle: [ ] no\n---\n[ ] not a task\r\n\n```\n- [ ] code\n```\n- [ ] One `- [ ] span`\r\n  * [X] Two \u{e9}\n\n> 1. [ ] Three\n\n- plain\n- [ ] Four";
        let options = MarkdownOptions { front_matter: true, ..MarkdownOptions::default() };
        assert_eq!(task_states(&markdown_blocks(text, &options)), vec![false, true, false, false]);
        for (task, from, to) in [(0, "- [ ] One", "- [x] One"), (1, "[X] Two", "[ ] Two"), (2, "[ ] Three", "[x] Three"), (3, "[ ] Four", "[x] Four")] {
            assert_eq!(toggle_task(text, &options, task).as_deref(), Some(text.replace(from, to).as_str()));
        }
        assert_eq!(toggle_task(text, &options, 4), None);
        // What the text doesn't hold itself can't be changed in it
        assert_eq!(toggle_task_read("{LIST}", 0, |t| task_states(&markdown_blocks(&t.replace("{LIST}", "- [ ] a"), &options))), None);
        // A long list takes few readings
        let long = "- [ ] a\n".repeat(1000);
        let reads = std::cell::Cell::new(0);
        let last = toggle_task_read(&long, 999, |t| {
            reads.set(reads.get() + 1);
            task_states(&markdown_blocks(t, &options))
        });
        assert!(last.is_some_and(|t| t.ends_with("- [ ] a\n- [x] a\n")));
        assert!(reads.get() < 20, "{}", reads.get());
    }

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
        assert_eq!(texts("- parent\n    - child"), "\u{2022} parent\n  \u{2022} child");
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
        // (HTML's tags show nothing, only the text between them, as GitHub draws it)
        assert_eq!(texts("<div>html</div>"), "html");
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

    /// Comments that never close take work in step with the text too: where comments close is
    /// found once for the text, not looked for through the next 4 KB by each `<!--` (a megabyte
    /// of them in a line took about 5 s). One that closes within its window is still left out,
    /// and one whose `-->` is past it is shown as written.
    #[test]
    fn comment_openers_that_never_close_are_read_once() {
        let line = format!("a {}", "<!--".repeat(50_000));
        SCANNED.with(|s| s.set(0));
        assert_eq!(texts(&line), line, "shown as written");
        let read = SCANNED.with(|s| s.get());
        assert!(read <= 40 * line.len(), "{read} bytes read for {}", line.len());
        assert_eq!(texts("a <!-- b --> c <!-- d"), "a  c <!-- d");
        assert_eq!(texts("a <!----> b"), "a  b");
        assert_eq!(texts("a <!---> b"), "a <!---> b", "its own dashes aren't its end's");
        let far = format!("a <!--{}--> b", "x".repeat(MOST_INLINE));
        assert_eq!(texts(&far), far, "an end past the window isn't looked for");
        let near = format!("a <!--{}--> b", "x".repeat(MOST_INLINE - 3));
        assert_eq!(texts(&near), "a  b", "one ending as the window does is");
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

    /// A fence's info string is its language, and its title after the language's colon, as Web
    /// UI writes it.
    #[test]
    fn a_fences_title_follows_its_language_after_a_colon_as_web_ui_writes_it() {
        assert_eq!(fence_info("pwsh:Variables in a script"), (String::from("pwsh"), String::from("Variables in a script")));
        assert_eq!(fence_info(" rust ignore"), (String::from("rust"), String::new()));
        assert_eq!(fence_info(""), (String::new(), String::new()));
        let blocks = markdown_blocks("````md:A step with a script\nInstall\n````", &MarkdownOptions::default());
        assert_eq!(blocks[0], MarkdownBlock::Code { language: "md".into(), title: "A step with a script".into(), code: "Install".into() });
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

    /// A fenced block is one code block of all its lines with its language, not a line of inline
    /// code each (2026-12-07: a README's blocks showed as strips of inline code); lists are lists
    /// of items holding blocks of their own (nested lists, tasks, a paragraph run on lazily, and
    /// a numbered one's start); a rule is a rule.
    #[test]
    fn code_lists_and_rules_are_read_as_blocks_of_their_own() {
        let blocks = markdown_blocks("Intro\n\n```rust\nfn a() {}\n\nlet b = 1;\n```\n\n---\n\n3. three\n   run on\nlazily\n4. four\n   - [x] done\n   - [ ] todo\n\nAfter\n\n    indented", &MarkdownOptions::default());
        assert!(matches!(&blocks[0], MarkdownBlock::Text(t) if t.plain_text() == "Intro"), "{blocks:?}");
        assert_eq!(blocks[1], MarkdownBlock::Code { language: "rust".into(), title: String::new(), code: "fn a() {}\n\nlet b = 1;".into() });
        assert_eq!(blocks[2], MarkdownBlock::Rule);
        let MarkdownBlock::List { start, tight, items } = &blocks[3] else { panic!("{blocks:?}") };
        assert_eq!((*start, *tight, items.len()), (Some(3), true, 2));
        assert!(matches!(&items[0].blocks[..], [MarkdownBlock::Text(t)] if t.plain_text() == "three run on lazily"), "{items:?}");
        let MarkdownBlock::List { start: None, items: tasks, .. } = &items[1].blocks[1] else { panic!("{items:?}") };
        assert_eq!(tasks.iter().map(|t| t.task).collect::<Vec<_>>(), [Some(true), Some(false)]);
        assert_eq!(tasks[1].blocks[0].plain_text(), "todo");
        assert_eq!(blocks[5], MarkdownBlock::Code { language: String::new(), title: String::new(), code: "indented".into() });
        // A blank line between items makes the list loose
        assert!(matches!(&markdown_blocks("- a\n\n- b", &MarkdownOptions::default())[0], MarkdownBlock::List { tight: false, items, .. } if items.len() == 2));
        // A fence in an item is the item's code, its lines from the item's indent
        let blocks = markdown_blocks("1. Step\n\n   ```sh\n   cmd --flag\n     more\n   ```\n2. Next", &MarkdownOptions::default());
        let MarkdownBlock::List { items, .. } = &blocks[0] else { panic!("{blocks:?}") };
        assert_eq!(items[0].blocks[1], MarkdownBlock::Code { language: "sh".into(), title: String::new(), code: "cmd --flag\n  more".into() });
        assert_eq!(items.len(), 2);
    }

    /// HTML in markdown shows only its text, as GitHub draws it: comments (a page's
    /// `<!-- segment -->`) and an app's own elements show nothing, an image its `alt` text and
    /// `<br>` a line break; in code they're the code's (2026-12-07: they were shown as written).
    #[test]
    fn html_comments_and_tags_show_only_the_text_between_them() {
        let read = |md: &str| markdown_blocks(md, &MarkdownOptions::default());
        assert_eq!(read("<!-- segment -->"), []);
        assert_eq!(read("<!--\nmany\nlines\n-->\nAfter")[0].plain_text(), "After");
        assert_eq!(read("<app-files data-path=\"a\"\n  data-x=\"b\"></app-files>"), []);
        assert_eq!(read("<webui-dropdown label=\"x\"></webui-dropdown>\n\nText").len(), 1);
        assert_eq!(read("<p align=\"center\">\n  <img src=\"logo.png\" alt=\"The Logo\">\n</p>")[0].plain_text(), "The Logo");
        assert_eq!(texts("One<br>two <!-- note --> three"), "One\ntwo  three");
        assert_eq!(texts("Keep `<b>` and `<!-- this -->` in code"), "Keep <b> and <!-- this --> in code");
        assert_eq!(texts("a < b and c > d"), "a < b and c > d", "not tags");
        assert_eq!(texts("Mail <me@example.com> or <https://x.dev>"), "Mail <me@example.com> or https://x.dev");
    }

    /// A file's front matter, when asked for, is a block of its own of its fields (quotes taken
    /// off), not a rule and a heading of its lines (2026-12-07: a page's `title: "" subtitle: ""`
    /// was a heading); without it, or never closed, the lines are what they are.
    #[test]
    fn front_matter_is_read_only_when_asked_for() {
        let md = "---\ntitle: \"Dev\"\nsubtitle: ''\ntags:\n  - a\n  - b\n---\n\n# Body";
        let blocks = markdown_blocks(md, &MarkdownOptions { front_matter: true, ..Default::default() });
        assert_eq!(blocks[0], MarkdownBlock::FrontMatter(vec![("title".into(), "Dev".into()), ("subtitle".into(), String::new()), ("tags".into(), "a b".into())]));
        assert!(matches!(&blocks[1], MarkdownBlock::Heading { level: 1, .. }), "{blocks:?}");
        assert!(matches!(markdown_blocks(md, &MarkdownOptions::default())[0], MarkdownBlock::Rule));
        let open = markdown_blocks("---\ntitle: x\n", &MarkdownOptions { front_matter: true, ..Default::default() });
        assert!(!open.iter().any(|b| matches!(b, MarkdownBlock::FrontMatter(_))), "{open:?}");
    }
}
