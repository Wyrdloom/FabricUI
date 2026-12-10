//! What every widget is, for assistive technology (screen readers) and for tests: a tree of
//! nodes built each frame as widgets are drawn, each with its role, label, value and state.
//!
//! The tree is Fabric UI's own. With the `accesskit` feature, `AccessTree::to_accesskit` turns it
//! into AccessKit's, which bridges to each platform's accessibility API (UI Automation on
//! Windows, NSAccessibility on macOS, AT-SPI on Linux); requests from a screen reader come back
//! as `InputEvent::Access`. The test harness (`Harness`) finds widgets in the same tree.

use crate::context::Id;
use crate::geom::{Rect, Vec2};
use std::collections::HashMap;

/// What a widget is.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum Role {
    /// The whole window.
    Window,
    /// A UI's region (`Context::ui`), or a group of widgets.
    #[default]
    Group,
    /// A titled panel or section.
    Region,
    Label,
    Heading,
    Paragraph,
    Link,
    Button,
    /// A button that stays pressed or not (a selectable, a segment).
    ToggleButton,
    CheckBox,
    Switch,
    RadioButton,
    RadioGroup,
    Slider,
    /// A number changed by dragging or typing.
    SpinButton,
    TextInput,
    MultilineTextInput,
    /// Text that can be selected and copied, not edited.
    Document,
    ComboBox,
    ListBox,
    ListBoxOption,
    List,
    ListItem,
    Menu,
    MenuBar,
    MenuItem,
    MenuItemCheckBox,
    TabList,
    Tab,
    TabPanel,
    Tree,
    TreeItem,
    Table,
    Row,
    Cell,
    ColumnHeader,
    ScrollView,
    ScrollBar,
    Splitter,
    Dialog,
    AlertDialog,
    Alert,
    /// A message that comes and goes (a toast), read out without taking focus.
    Status,
    Tooltip,
    Image,
    Separator,
    ProgressIndicator,
    Toolbar,
    ColorWell,
    Terminal,
    /// A code editor.
    Code,
}

/// A check box's or toggle's state.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Toggled {
    False,
    True,
    /// Some of what it stands for (a tree's folder with some children chosen).
    Mixed,
}

impl From<bool> for Toggled {
    fn from(b: bool) -> Toggled {
        if b { Toggled::True } else { Toggled::False }
    }
}

/// Which way a table's column is sorted (its header's state).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum SortDirection {
    /// Smallest first (A to Z, oldest first).
    Ascending,
    /// Largest first (Z to A, newest first).
    Descending,
}

impl SortDirection {
    /// The other way.
    pub fn reversed(self) -> SortDirection {
        match self {
            SortDirection::Ascending => SortDirection::Descending,
            SortDirection::Descending => SortDirection::Ascending,
        }
    }
}

/// A slider's or number field's value and range.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct Numeric {
    pub value: f64,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub step: Option<f64>,
}

/// One widget in the tree.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AccessNode {
    pub id: Id,
    pub role: Role,
    /// What it's called: a button's text, a field's label.
    pub label: String,
    /// What it holds: a field's text, a combo's choice, a slider's value as shown.
    pub value: Option<String>,
    /// More about it (its tooltip, a hint).
    pub description: Option<String>,
    /// Where it is, in points.
    pub rect: Rect,
    pub parent: Option<Id>,
    pub children: Vec<Id>,
    pub disabled: bool,
    /// Can take keyboard focus (in the Tab order).
    pub focusable: bool,
    /// Responds to a click, though it may not be in the Tab order (a tab bar's tabs and a list's
    /// rows are one stop, arrows moving among them): a screen reader may click it.
    pub clickable: bool,
    pub focused: bool,
    pub toggled: Option<Toggled>,
    pub expanded: Option<bool>,
    pub selected: Option<bool>,
    pub numeric: Option<Numeric>,
    /// A heading's level, or a tree item's depth (from 1).
    pub level: Option<u32>,
    /// Place in its list and the list's length (from 1), for list items, tabs and options.
    pub position: Option<(u32, u32)>,
    pub read_only: bool,
    /// A field's selection, in characters (anchor, caret).
    pub text_selection: Option<(usize, usize)>,
    /// A field's text as drawn, a row at a time, so a screen reader can find characters on
    /// screen (`TextRow::from_galley`). Empty when not known: the text then goes a line at a
    /// time, with the field's bounds.
    pub text_rows: Vec<TextRow>,
    /// Where a link goes.
    pub url: Option<String>,
    /// Its keyboard shortcut, as shown ("Ctrl+S").
    pub shortcut: Option<String>,
    /// Laid out but not in view (scrolled out, clipped).
    pub offscreen: bool,
    /// Can be scrolled into view (`AccessAction::ScrollIntoView`): it's in a scroll area, or its
    /// widget scrolls it itself (a list's row). Out of view, it stays in AccessKit's tree.
    pub scrolls_into_view: bool,
    /// A dialog that keeps focus until closed.
    pub modal: bool,
    /// A column header's sort, when its column is the one sorted by.
    pub sort: Option<SortDirection>,
    /// The item the keyboard is on inside this widget, which keeps focus itself (a list's
    /// current row, a tree's current item): a screen reader reads it as focused.
    pub active_descendant: Option<Id>,
    /// Has a context menu, which a screen reader can ask for (`AccessAction::ShowContextMenu`).
    pub context_menu: bool,
}

/// One row of a field's text as drawn.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextRow {
    /// The row's first character, in the field's value (in characters, not bytes).
    pub char_start: usize,
    /// Where the row is, in points.
    pub rect: Rect,
    /// Where each character on the row is drawn: its left and right x, in points. A line break
    /// after the row's characters is drawn nowhere.
    pub spans: Vec<[f32; 2]>,
    /// Its text runs right to left.
    pub rtl: bool,
}

impl TextRow {
    /// The rows of `galley` (a field's whole value laid out) drawn with its top-left at
    /// `origin`.
    pub fn from_galley(galley: &crate::text::Galley, origin: crate::geom::Vec2) -> Vec<TextRow> {
        galley
            .rows
            .iter()
            .map(|r| {
                let xs = r.x.iter().copied().chain(r.spans.iter().flatten().copied());
                let (x0, x1) = xs.fold((f32::INFINITY, f32::NEG_INFINITY), |(a, b), x| (a.min(x), b.max(x)));
                let (x0, x1) = if x0 <= x1 { (x0, x1) } else { (0.0, 0.0) };
                TextRow {
                    char_start: r.char_start,
                    rect: Rect::from_min_max(crate::geom::vec2(origin.x + x0, origin.y + r.y), crate::geom::vec2(origin.x + x1, origin.y + r.y + r.height)),
                    spans: r.spans.iter().map(|s| [origin.x + s[0], origin.x + s[1]]).collect(),
                    rtl: r.x.len() > 1 && r.x[r.x.len() - 1] < r.x[0],
                }
            })
            .collect()
    }
}

/// What a screen reader asks a widget to do (`InputEvent::Access`).
#[derive(Clone, Debug, PartialEq)]
pub struct AccessRequest {
    pub target: Id,
    pub action: AccessAction,
}

#[derive(Clone, Debug, PartialEq)]
pub enum AccessAction {
    /// Its default action: press a button, toggle a check box, open a combo.
    Click,
    Focus,
    Blur,
    Expand,
    Collapse,
    Increment,
    Decrement,
    /// Set a field's text, or a slider's value.
    SetValue(String),
    SetNumber(f64),
    ScrollIntoView,
    ShowContextMenu,
    /// Select characters `start..end` of a field (or place the caret, when equal).
    SetTextSelection(usize, usize),
}

/// A frame's tree of widgets, in the order they were drawn (a parent before its children).
#[derive(Clone, Debug, Default)]
pub struct AccessTree {
    nodes: Vec<AccessNode>,
    /// The window's node.
    pub root: Id,
    /// The focused widget.
    pub focus: Option<Id>,
    index: HashMap<Id, usize>,
}

impl AccessTree {
    /// The window's root node's id.
    pub const ROOT: Id = Id(0x00fa_b51c_0000_0001);

    pub(crate) fn new() -> AccessTree {
        let root = AccessNode { id: Self::ROOT, role: Role::Window, ..Default::default() };
        let mut t = AccessTree { nodes: vec![root], root: Self::ROOT, focus: None, index: HashMap::new() };
        t.index.insert(Self::ROOT, 0);
        t
    }

    pub fn get(&self, id: Id) -> Option<&AccessNode> {
        self.index.get(&id).map(|&i| &self.nodes[i])
    }

    pub(crate) fn get_mut(&mut self, id: Id) -> Option<&mut AccessNode> {
        self.index.get(&id).map(|&i| &mut self.nodes[i])
    }

    /// The node for `id` under `parent`, added if it isn't there yet this frame (a widget
    /// drawn twice keeps one node, updated).
    pub(crate) fn node(&mut self, id: Id, parent: Id, role: Role, rect: Rect) -> &mut AccessNode {
        if let Some(&i) = self.index.get(&id) {
            let n = &mut self.nodes[i];
            n.role = role;
            n.rect = n.rect.union(&rect);
            return n;
        }
        let parent = if self.index.contains_key(&parent) { parent } else { self.root };
        let i = self.nodes.len();
        self.nodes.push(AccessNode { id, role, rect, parent: Some(parent), ..Default::default() });
        self.index.insert(id, i);
        let pi = self.index[&parent];
        self.nodes[pi].children.push(id);
        &mut self.nodes[i]
    }

    /// How many nodes there are this frame so far (to drop those made after, with `truncate`).
    pub(crate) fn len(&self) -> usize {
        self.nodes.len()
    }

    /// Moves the nodes made after the first `len` by `by` (what a dialog drew, moved before it's
    /// seen, as its painting is).
    pub(crate) fn shift_since(&mut self, len: usize, by: Vec2) {
        for node in self.nodes.iter_mut().skip(len.max(1)) {
            node.rect = Rect::from_min_size(node.rect.min + by, node.rect.size());
        }
    }

    /// Drops the nodes made after the first `len` (widgets laid out only to be measured, which
    /// no one sees).
    pub(crate) fn truncate(&mut self, len: usize) {
        while self.nodes.len() > len.max(1) {
            let Some(n) = self.nodes.pop() else { break };
            self.index.remove(&n.id);
            if let Some(p) = n.parent
                && let Some(&pi) = self.index.get(&p) {
                    let children = &mut self.nodes[pi].children;
                    if let Some(at) = children.iter().rposition(|c| *c == n.id) {
                        children.remove(at);
                    }
                }
            if self.focus == Some(n.id) {
                self.focus = None;
            }
        }
    }

    /// Every node, in drawing order.
    pub fn iter(&self) -> impl Iterator<Item = &AccessNode> {
        self.nodes.iter()
    }

    /// Every node, in drawing order, the window's first.
    pub fn nodes(&self) -> &[AccessNode] {
        &self.nodes
    }

    /// The first node with `role` whose label is `label`.
    pub fn find(&self, role: Role, label: &str) -> Option<&AccessNode> {
        self.nodes.iter().find(|n| n.role == role && n.label == label)
    }

    /// Every node with `role`.
    pub fn all(&self, role: Role) -> Vec<&AccessNode> {
        self.nodes.iter().filter(|n| n.role == role).collect()
    }

    /// The first node whose label is `label`, whatever its role.
    pub fn find_label(&self, label: &str) -> Option<&AccessNode> {
        self.nodes.iter().find(|n| n.label == label)
    }

    /// The nodes under `id`, depth first, in order.
    pub fn descendants(&self, id: Id) -> Vec<&AccessNode> {
        let mut out = Vec::new();
        let mut stack: Vec<Id> = self.get(id).map(|n| n.children.iter().rev().copied().collect()).unwrap_or_default();
        while let Some(c) = stack.pop() {
            if let Some(n) = self.get(c) {
                out.push(n);
                stack.extend(n.children.iter().rev().copied());
            }
        }
        out
    }

    /// Whether `id` is `ancestor` or under it.
    pub fn is_within(&self, id: Id, ancestor: Id) -> bool {
        let mut at = Some(id);
        while let Some(a) = at {
            if a == ancestor {
                return true;
            }
            at = self.get(a).and_then(|n| n.parent);
        }
        false
    }

    /// The tree as indented text, one node a line (role, label, value and state): for tests and
    /// for looking at what a screen reader gets.
    pub fn dump(&self) -> String {
        let mut out = String::new();
        let mut stack = vec![(self.root, 0usize)];
        while let Some((id, depth)) = stack.pop() {
            let Some(n) = self.get(id) else { continue };
            out.push_str(&"  ".repeat(depth));
            out.push_str(&format!("{:?}", n.role));
            if !n.label.is_empty() {
                out.push_str(&format!(" {:?}", n.label));
            }
            if let Some(v) = &n.value {
                out.push_str(&format!(" = {v:?}"));
            }
            for (on, word) in [(n.focused, "focused"), (n.disabled, "disabled"), (n.selected == Some(true), "selected"), (n.expanded == Some(true), "expanded"), (n.expanded == Some(false), "collapsed"), (n.toggled == Some(Toggled::True), "checked"), (n.toggled == Some(Toggled::Mixed), "mixed"), (n.sort == Some(SortDirection::Ascending), "ascending"), (n.sort == Some(SortDirection::Descending), "descending")] {
                if on {
                    out.push_str(&format!(" [{word}]"));
                }
            }
            out.push('\n');
            for c in n.children.iter().rev() {
                stack.push((*c, depth + 1));
            }
        }
        out
    }
}

#[cfg(feature = "accesskit")]
pub use accesskit_bridge::TextRuns;

#[cfg(feature = "accesskit")]
mod accesskit_bridge {
    use super::*;
    use accesskit as ak;

    /// One line (or row, when the field says how its text is drawn) of a field's text as
    /// AccessKit takes it: a `TextRun` node under the field.
    struct Run {
        id: ak::NodeId,
        /// The line, with its line break when it has one.
        text: String,
        /// Each character's length in bytes (a cluster: a letter with its accents, an emoji
        /// with its modifiers; a line break is one).
        lengths: Vec<u8>,
        /// The field's character offset (Fabric UI's) of each character's start, then of the
        /// run's end.
        offsets: Vec<usize>,
        /// Where the row is drawn, its characters' places (from its start: the left, or the
        /// right when it runs right to left) and widths, in points; None when not known.
        drawn: Option<Drawn>,
        /// The characters (of the run's) words start at, as moving by words stops at them.
        word_starts: Vec<u8>,
    }

    /// The most characters a run has: AccessKit counts them in a byte (`word_starts`), so a
    /// longer line goes in several runs.
    const MAX_RUN: usize = 255;

    struct Drawn {
        rect: Rect,
        positions: Vec<f32>,
        widths: Vec<f32>,
        rtl: bool,
    }

    /// Whether `rows` are `chars` as drawn: in order, with nothing between one row's characters
    /// and the next's but a line break.
    fn rows_fit(rows: &[TextRow], chars: &[char]) -> bool {
        let fits = |end: usize, next: usize| end == next || (end + 1 == next && chars.get(end) == Some(&'\n'));
        rows.first().is_some_and(|r| r.char_start == 0)
            && rows.windows(2).all(|w| fits(w[0].char_start + w[0].spans.len(), w[1].char_start))
            && rows.last().is_some_and(|r| r.char_start + r.spans.len() == chars.len())
    }

    /// A field's text as runs: one a row as drawn, or one a line when the rows aren't known (for
    /// a node with a value and a text selection).
    fn runs_of(n: &AccessNode) -> Vec<Run> {
        let (Some(value), Some(_)) = (&n.value, n.text_selection) else { return Vec::new() };
        let chars: Vec<char> = value.chars().collect();
        let starts = crate::text::cluster_starts(&chars);
        // Each run's characters, and its row when known
        let parts: Vec<(usize, usize, Option<&TextRow>)> = if rows_fit(&n.text_rows, &chars) {
            let rows = &n.text_rows;
            rows.iter().enumerate().map(|(i, r)| (r.char_start, rows.get(i + 1).map_or(chars.len(), |n| n.char_start), Some(r))).collect()
        } else {
            let mut parts = Vec::new();
            let mut at = 0;
            for (i, c) in chars.iter().enumerate() {
                if *c == '\n' {
                    parts.push((at, i + 1, None));
                    at = i + 1;
                }
            }
            // (After a last line break, an empty line the caret can be on)
            parts.push((at, chars.len(), None));
            parts
        };
        let mut out = Vec::new();
        for (i, (from, to, row)) in parts.into_iter().enumerate() {
            let (mut lengths, mut offsets) = (Vec::new(), Vec::new());
            // Each character's place and width, from the row's start in its direction
            let (mut positions, mut widths) = (Vec::new(), Vec::new());
            let mut place = |a: usize, b: usize| {
                let Some(r) = row else { return };
                let spans = (a..b).filter_map(|k| r.spans.get(k - r.char_start));
                let (l, rt) = spans.fold((f32::INFINITY, f32::NEG_INFINITY), |(l, rt), s| (l.min(s[0]), rt.max(s[1])));
                // A line break, drawn nowhere: at the row's end
                let (l, rt) = if l <= rt { (l, rt) } else if r.rtl { (r.rect.min.x, r.rect.min.x) } else { (r.rect.max.x, r.rect.max.x) };
                positions.push(if r.rtl { r.rect.max.x - rt } else { l - r.rect.min.x });
                widths.push(rt - l);
            };
            let mut j = from;
            while j < to {
                let mut end = j + 1;
                while end < to && starts[end] == j && chars[end] != '\n' && chars[j] != '\n' {
                    end += 1;
                }
                let bytes: usize = chars[j..end].iter().map(|c| c.len_utf8()).sum();
                if bytes <= u8::MAX as usize {
                    lengths.push(bytes as u8);
                    offsets.push(j);
                    place(j, end);
                } else {
                    // A cluster too long for a length: a character at a time
                    for (k, c) in chars.iter().enumerate().take(end).skip(j) {
                        lengths.push(c.len_utf8() as u8);
                        offsets.push(k);
                        place(k, k + 1);
                    }
                }
                j = end;
            }
            offsets.push(to);
            // Words start where Ctrl+Left stops: a word's first character after anything else
            // (what follows a word, spaces and punctuation, goes with it)
            let word = |o: usize| starts[o] == o && crate::widgets::is_word(chars[o]) && (o == 0 || !crate::widgets::is_word(chars[starts[o - 1]]));
            let count = lengths.len();
            let mut a = 0;
            loop {
                let b = (a + MAX_RUN).min(count);
                let drawn = row.map(|r| {
                    let (p, w) = (&positions[a..b], &widths[a..b]);
                    if a == 0 && b == count {
                        return Drawn { rect: r.rect, positions: p.to_vec(), widths: w.to_vec(), rtl: r.rtl };
                    }
                    // A piece of a long row: its own bounds, its characters' places from them
                    let lo = p.iter().copied().fold(f32::INFINITY, f32::min);
                    let hi = p.iter().zip(w).map(|(p, w)| p + w).fold(f32::NEG_INFINITY, f32::max);
                    let (lo, hi) = if lo <= hi { (lo, hi) } else { (0.0, 0.0) };
                    let (x0, x1) = if r.rtl { (r.rect.max.x - hi, r.rect.max.x - lo) } else { (r.rect.min.x + lo, r.rect.min.x + hi) };
                    let rect = Rect::from_min_max(crate::geom::vec2(x0, r.rect.min.y), crate::geom::vec2(x1, r.rect.max.y));
                    Drawn { rect, positions: p.iter().map(|x| x - lo).collect(), widths: w.to_vec(), rtl: r.rtl }
                });
                let word_starts = (a..b).filter(|&c| word(offsets[c])).map(|c| (c - a) as u8).collect();
                let id = ak::NodeId(n.id.with(("text run", i, a)).0);
                out.push(Run { id, text: chars[offsets[a]..offsets[b]].iter().collect(), lengths: lengths[a..b].to_vec(), offsets: offsets[a..=b].to_vec(), drawn, word_starts });
                a = b;
                if a >= count {
                    break;
                }
            }
        }
        out
    }

    /// Where character offset `c` of a field is in its runs. The caret at a line's end is on its
    /// line break, as AccessKit asks.
    fn position(runs: &[Run], c: usize) -> Option<ak::TextPosition> {
        let last = runs.last()?;
        let run = runs.iter().find(|r| c < *r.offsets.last().unwrap_or(&0)).unwrap_or(last);
        let index = run.offsets.partition_point(|&o| o <= c).saturating_sub(1);
        Some(ak::TextPosition { node: run.id, character_index: index.min(run.lengths.len()) })
    }

    /// The text runs a tree's fields went to AccessKit as (`AccessTree::text_runs`): to read a
    /// screen reader's text selections back as Fabric UI's character offsets.
    #[derive(Clone, Debug, Default)]
    pub struct TextRuns {
        /// Each run's field, and the field's character offset of each of its characters, then
        /// of its end.
        runs: HashMap<ak::NodeId, (Id, Vec<usize>)>,
    }

    impl TextRuns {
        /// Position `p` as its field and a character offset in it.
        fn offset(&self, p: &ak::TextPosition) -> Option<(Id, usize)> {
            let (field, offsets) = self.runs.get(&p.node)?;
            Some((*field, *offsets.get(p.character_index).or(offsets.last())?))
        }

        /// A request from AccessKit's adapter as Fabric UI's (for `InputEvent::Access`), text
        /// selections read in the runs of the tree last sent; None for one Fabric UI doesn't act on.
        pub fn request(&self, r: &ak::ActionRequest) -> Option<AccessRequest> {
            if let (ak::Action::SetTextSelection, Some(ak::ActionData::SetTextSelection(sel))) = (r.action, &r.data) {
                let (field, anchor) = self.offset(&sel.anchor)?;
                let (other, focus) = self.offset(&sel.focus)?;
                if other != field {
                    return None;
                }
                return Some(AccessRequest { target: field, action: AccessAction::SetTextSelection(anchor, focus) });
            }
            AccessRequest::from_accesskit(r)
        }
    }

    fn role(r: Role) -> ak::Role {
        match r {
            Role::Window => ak::Role::Window,
            Role::Group => ak::Role::Group,
            Role::Region => ak::Role::Region,
            Role::Label => ak::Role::Label,
            Role::Heading => ak::Role::Heading,
            Role::Paragraph => ak::Role::Paragraph,
            Role::Link => ak::Role::Link,
            Role::Button => ak::Role::Button,
            Role::ToggleButton => ak::Role::Button,
            Role::CheckBox => ak::Role::CheckBox,
            Role::Switch => ak::Role::Switch,
            Role::RadioButton => ak::Role::RadioButton,
            Role::RadioGroup => ak::Role::RadioGroup,
            Role::Slider => ak::Role::Slider,
            Role::SpinButton => ak::Role::SpinButton,
            Role::TextInput => ak::Role::TextInput,
            Role::MultilineTextInput => ak::Role::MultilineTextInput,
            Role::Document => ak::Role::Document,
            Role::ComboBox => ak::Role::ComboBox,
            Role::ListBox => ak::Role::ListBox,
            Role::ListBoxOption => ak::Role::ListBoxOption,
            Role::List => ak::Role::List,
            Role::ListItem => ak::Role::ListItem,
            Role::Menu => ak::Role::Menu,
            Role::MenuBar => ak::Role::MenuBar,
            Role::MenuItem => ak::Role::MenuItem,
            Role::MenuItemCheckBox => ak::Role::MenuItemCheckBox,
            Role::TabList => ak::Role::TabList,
            Role::Tab => ak::Role::Tab,
            Role::TabPanel => ak::Role::TabPanel,
            Role::Tree => ak::Role::Tree,
            Role::TreeItem => ak::Role::TreeItem,
            Role::Table => ak::Role::Table,
            Role::Row => ak::Role::Row,
            Role::Cell => ak::Role::Cell,
            Role::ColumnHeader => ak::Role::ColumnHeader,
            Role::ScrollView => ak::Role::ScrollView,
            Role::ScrollBar => ak::Role::ScrollBar,
            Role::Splitter => ak::Role::Splitter,
            Role::Dialog => ak::Role::Dialog,
            Role::AlertDialog => ak::Role::AlertDialog,
            Role::Alert => ak::Role::Alert,
            Role::Status => ak::Role::Status,
            Role::Tooltip => ak::Role::Tooltip,
            Role::Image => ak::Role::Image,
            Role::Separator => ak::Role::GenericContainer,
            Role::ProgressIndicator => ak::Role::ProgressIndicator,
            Role::Toolbar => ak::Role::Toolbar,
            Role::ColorWell => ak::Role::ColorWell,
            Role::Terminal => ak::Role::Terminal,
            Role::Code => ak::Role::Code,
        }
    }

    impl AccessTree {
        /// The tree as AccessKit's, for its platform adapters (`accesskit_winit::Adapter::
        /// update_if_active`). Bounds are in the window's pixels: `pixels_per_point` is its
        /// scale, and `origin` where the UI is drawn in it (in points).
        pub fn to_accesskit(&self, pixels_per_point: f32, origin: crate::geom::Vec2) -> ak::TreeUpdate {
            let k = pixels_per_point as f64;
            let nodes = self
                .nodes
                .iter()
                .flat_map(|n| {
                    let mut a = ak::Node::new(role(n.role));
                    let r = n.rect.translate(origin);
                    if r.min.x.is_finite() && r.max.x.is_finite() {
                        a.set_bounds(ak::Rect { x0: r.min.x as f64 * k, y0: r.min.y as f64 * k, x1: r.max.x as f64 * k, y1: r.max.y as f64 * k });
                    }
                    if !n.label.is_empty() {
                        a.set_label(n.label.clone());
                    }
                    if let Some(v) = &n.value {
                        a.set_value(v.clone());
                    } else if n.role == Role::Label && !n.label.is_empty() {
                        // AccessKit reads a label's text from its value: with only a label, screen readers had its
                        // name empty (2026-12-10, found reading the demo over AT-SPI)
                        a.set_value(n.label.clone());
                    }
                    if let Some(d) = &n.description {
                        a.set_description(d.clone());
                    }
                    a.set_children(n.children.iter().map(|c| ak::NodeId(c.0)).collect::<Vec<_>>());
                    if n.disabled {
                        a.set_disabled();
                    }
                    if n.read_only {
                        a.set_read_only();
                    }
                    if n.modal {
                        a.set_modal();
                    }
                    // Out of view: a screen reader still finds what can be scrolled into view (a scroll
                    // view clips its children, so it knows which are out of it); what can't is hidden
                    if n.offscreen && !n.scrolls_into_view {
                        a.set_hidden();
                    }
                    if n.scrolls_into_view {
                        a.add_action(ak::Action::ScrollIntoView);
                    }
                    if n.role == Role::ScrollView {
                        a.set_clips_children();
                    }
                    if let Some(t) = n.toggled {
                        a.set_toggled(match t {
                            Toggled::False => ak::Toggled::False,
                            Toggled::True => ak::Toggled::True,
                            Toggled::Mixed => ak::Toggled::Mixed,
                        });
                    }
                    if let Some(e) = n.expanded {
                        a.set_expanded(e);
                        a.add_action(if e { ak::Action::Collapse } else { ak::Action::Expand });
                    }
                    if let Some(sel) = n.selected {
                        a.set_selected(sel);
                    }
                    if let Some(num) = n.numeric {
                        a.set_numeric_value(num.value);
                        if let Some(v) = num.min {
                            a.set_min_numeric_value(v);
                        }
                        if let Some(v) = num.max {
                            a.set_max_numeric_value(v);
                        }
                        if let Some(v) = num.step {
                            a.set_numeric_value_step(v);
                        }
                        a.add_action(ak::Action::Increment);
                        a.add_action(ak::Action::Decrement);
                        a.add_action(ak::Action::SetValue);
                    }
                    if let Some(l) = n.level {
                        a.set_level(l as usize);
                    }
                    if let Some((p, of)) = n.position {
                        a.set_position_in_set(p as usize);
                        a.set_size_of_set(of as usize);
                    }
                    if let Some(u) = &n.url {
                        a.set_url(u.clone());
                    }
                    if let Some(d) = n.sort {
                        a.set_sort_direction(match d {
                            SortDirection::Ascending => ak::SortDirection::Ascending,
                            SortDirection::Descending => ak::SortDirection::Descending,
                        });
                    }
                    if let Some(d) = n.active_descendant {
                        a.set_active_descendant(ak::NodeId(d.0));
                    }
                    if let Some(sc) = &n.shortcut {
                        a.set_keyboard_shortcut(sc.clone());
                    }
                    if n.focusable && !n.disabled {
                        a.add_action(ak::Action::Focus);
                    }
                    // (Anything that responds to a click, a Tab stop or not: a screen reader couldn't press a tab
                    // not shown, a list's row or a menu's item, which aren't, 2026-12-10)
                    if (n.focusable || n.clickable) && !n.disabled {
                        a.add_action(ak::Action::Click);
                    }
                    if matches!(n.role, Role::TextInput | Role::MultilineTextInput) && !n.read_only {
                        a.add_action(ak::Action::SetValue);
                    }
                    if n.context_menu && !n.disabled {
                        a.add_action(ak::Action::ShowContextMenu);
                    }
                    // A field's text as runs under it, and its selection in them
                    let runs = runs_of(n);
                    if let (Some((anchor, focus)), false) = (n.text_selection, runs.is_empty()) {
                        if let (Some(anchor), Some(focus)) = (position(&runs, anchor), position(&runs, focus)) {
                            a.set_text_selection(ak::TextSelection { anchor, focus });
                        }
                        a.add_action(ak::Action::SetTextSelection);
                        let mut children: Vec<ak::NodeId> = n.children.iter().map(|c| ak::NodeId(c.0)).collect();
                        children.extend(runs.iter().map(|r| r.id));
                        a.set_children(children);
                    }
                    let mut out = vec![(ak::NodeId(n.id.0), a)];
                    for run in runs {
                        let mut t = ak::Node::new(ak::Role::TextRun);
                        // Where it's drawn, and each character in it, when the field says
                        let b = run.drawn.as_ref().map_or(r, |d| d.rect.translate(origin));
                        if b.min.x.is_finite() && b.max.x.is_finite() {
                            t.set_bounds(ak::Rect { x0: b.min.x as f64 * k, y0: b.min.y as f64 * k, x1: b.max.x as f64 * k, y1: b.max.y as f64 * k });
                        }
                        if let Some(d) = run.drawn {
                            let px = pixels_per_point;
                            t.set_character_positions(d.positions.iter().map(|p| p * px).collect::<Vec<_>>());
                            t.set_character_widths(d.widths.iter().map(|w| w * px).collect::<Vec<_>>());
                            t.set_text_direction(if d.rtl { ak::TextDirection::RightToLeft } else { ak::TextDirection::LeftToRight });
                        }
                        t.set_value(run.text);
                        t.set_character_lengths(run.lengths);
                        if !run.word_starts.is_empty() {
                            t.set_word_starts(run.word_starts);
                        }
                        out.push((run.id, t));
                    }
                    out
                })
                .collect();
            let mut info = ak::TreeInfo::new(ak::NodeId(self.root.0));
            info.toolkit_name = Some("Fabric UI".into());
            info.toolkit_version = Some(env!("CARGO_PKG_VERSION").into());
            ak::TreeUpdate { nodes, tree: Some(info), tree_id: ak::TreeId::ROOT, focus: ak::NodeId(self.focus.unwrap_or(self.root).0) }
        }
    }

    impl AccessTree {
        /// The text runs `to_accesskit` makes of this tree's fields, for reading a screen
        /// reader's text selections back (`TextRuns::request`).
        pub fn text_runs(&self) -> TextRuns {
            let mut runs = HashMap::new();
            for n in &self.nodes {
                for r in runs_of(n) {
                    runs.insert(r.id, (n.id, r.offsets));
                }
            }
            TextRuns { runs }
        }
    }

    impl AccessRequest {
        /// A request from AccessKit's adapter as Fabric UI's (for `InputEvent::Access`), or None
        /// for one Fabric UI doesn't act on. A text selection is in a tree's runs, so is read by
        /// `TextRuns::request`.
        pub fn from_accesskit(r: &ak::ActionRequest) -> Option<AccessRequest> {
            let target = Id(r.target_node.0);
            let action = match (r.action, &r.data) {
                (ak::Action::Click, _) => AccessAction::Click,
                (ak::Action::Focus, _) => AccessAction::Focus,
                (ak::Action::Blur, _) => AccessAction::Blur,
                (ak::Action::Expand, _) => AccessAction::Expand,
                (ak::Action::Collapse, _) => AccessAction::Collapse,
                (ak::Action::Increment, _) => AccessAction::Increment,
                (ak::Action::Decrement, _) => AccessAction::Decrement,
                (ak::Action::ScrollIntoView, _) => AccessAction::ScrollIntoView,
                (ak::Action::ShowContextMenu, _) => AccessAction::ShowContextMenu,
                (ak::Action::SetValue, Some(ak::ActionData::Value(v))) => AccessAction::SetValue(v.to_string()),
                (ak::Action::SetValue, Some(ak::ActionData::NumericValue(v))) => AccessAction::SetNumber(*v),
                _ => return None,
            };
            Some(AccessRequest { target, action })
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::geom::{Vec2, vec2};

        #[test]
        fn the_tree_goes_to_accesskit_with_its_roles_state_and_focus() {
            let mut t = AccessTree::new();
            let g = Id::new("g");
            t.node(g, AccessTree::ROOT, Role::Region, Rect::from_min_size(Vec2::ZERO, vec2(100.0, 50.0))).label = "Lights".into();
            let c = t.node(Id::new("c"), g, Role::CheckBox, Rect::from_min_size(vec2(10.0, 10.0), vec2(20.0, 10.0)));
            c.label = "Shadows".into();
            c.toggled = Some(Toggled::True);
            c.focusable = true;
            t.focus = Some(Id::new("c"));
            let u = t.to_accesskit(2.0, vec2(5.0, 0.0));
            assert_eq!(u.focus, ak::NodeId(Id::new("c").0));
            assert_eq!(u.tree.as_ref().unwrap().root, ak::NodeId(AccessTree::ROOT.0));
            let (_, check) = u.nodes.iter().find(|(id, _)| *id == ak::NodeId(Id::new("c").0)).unwrap();
            assert_eq!(check.role(), ak::Role::CheckBox);
            assert_eq!(check.label(), Some("Shadows"));
            assert_eq!(check.toggled(), Some(ak::Toggled::True));
            assert!(check.supports_action(ak::Action::Click));
            assert_eq!(check.bounds(), Some(ak::Rect { x0: 30.0, y0: 20.0, x1: 70.0, y1: 40.0 }), "in the window's pixels");
            let (_, region) = u.nodes.iter().find(|(id, _)| *id == ak::NodeId(g.0)).unwrap();
            assert_eq!(region.children(), &[ak::NodeId(Id::new("c").0)]);
        }

        /// What responds to a click can be clicked by a screen reader, a Tab stop or not; only Tab stops are
        /// offered focus.
        #[test]
        fn what_responds_to_a_click_offers_it_to_accesskit_tab_stop_or_not() {
            let mut h = crate::Harness::new_state(|ui, tab: &mut usize| {
                ui.tabs(tab, &["Widgets", "Lists"]);
            }, 0);
            h.step();
            let u = h.output().access.to_accesskit(1.0, Vec2::ZERO);
            let get = |label: &str| u.nodes.iter().find(|(_, n)| n.label() == Some(label)).map(|(_, n)| n.clone()).unwrap();
            let (shown, other) = (get("Widgets"), get("Lists"));
            assert!(shown.supports_action(ak::Action::Click) && other.supports_action(ak::Action::Click), "both pressed");
            assert!(shown.supports_action(ak::Action::Focus) && !other.supports_action(ak::Action::Focus), "one Tab stop");
            // And clicking the one not shown shows it
            h.request(Role::Tab, "Lists", AccessAction::Click);
            h.step();
            assert_eq!(*h.state(), 1);
        }

        /// A label's text is its value to AccessKit, which names a label by its value (a screen reader read every
        /// label of the demo as nothing, given only their AccessKit labels).
        #[test]
        fn a_labels_text_goes_to_accesskit_as_its_value() {
            let mut t = AccessTree::new();
            let (l, v) = (Id::new("l"), Id::new("v"));
            t.node(l, AccessTree::ROOT, Role::Label, Rect::default()).label = "Clicked 1 times".into();
            // (One given a value of its own keeps it)
            let n = t.node(v, AccessTree::ROOT, Role::Label, Rect::default());
            n.label = "Size".into();
            n.value = Some("12 KB".into());
            let u = t.to_accesskit(1.0, Vec2::ZERO);
            let get = |id: Id| &u.nodes.iter().find(|(i, _)| *i == ak::NodeId(id.0)).unwrap().1;
            assert_eq!(get(l).value(), Some("Clicked 1 times"));
            assert_eq!(get(v).value(), Some("12 KB"));
        }

        #[test]
        fn a_node_with_a_context_menu_offers_it_to_accesskit() {
            let mut t = AccessTree::new();
            let (a, b, c) = (Id::new("a"), Id::new("b"), Id::new("c"));
            t.node(a, AccessTree::ROOT, Role::ListBoxOption, Rect::default()).context_menu = true;
            t.node(b, AccessTree::ROOT, Role::ListBoxOption, Rect::default());
            let n = t.node(c, AccessTree::ROOT, Role::ListBoxOption, Rect::default());
            n.context_menu = true;
            n.disabled = true;
            let u = t.to_accesskit(1.0, Vec2::ZERO);
            let get = |id: Id| &u.nodes.iter().find(|(i, _)| *i == ak::NodeId(id.0)).unwrap().1;
            assert!(get(a).supports_action(ak::Action::ShowContextMenu));
            assert!(!get(b).supports_action(ak::Action::ShowContextMenu), "only where there is one");
            assert!(!get(c).supports_action(ak::Action::ShowContextMenu), "not while disabled");
        }

        #[test]
        fn a_fields_text_and_selection_go_to_accesskit_as_text_runs_and_come_back() {
            let mut t = AccessTree::new();
            let f = Id::new("f");
            let n = t.node(f, AccessTree::ROOT, Role::MultilineTextInput, Rect::from_min_size(Vec2::ZERO, vec2(100.0, 40.0)));
            n.value = Some("ab\nce\u{0301}".into());
            n.text_selection = Some((1, 4));
            n.focusable = true;
            let u = t.to_accesskit(1.0, Vec2::ZERO);
            let get = |id: ak::NodeId| &u.nodes.iter().find(|(i, _)| *i == id).unwrap().1;
            let field = get(ak::NodeId(f.0));
            let runs: Vec<ak::NodeId> = field.children().to_vec();
            assert_eq!(runs.len(), 2, "a run a line");
            assert_eq!(get(runs[0]).role(), ak::Role::TextRun);
            assert_eq!(get(runs[0]).value(), Some("ab\n"));
            assert_eq!(get(runs[0]).character_lengths(), &[1, 1, 1]);
            assert_eq!(get(runs[1]).character_lengths(), &[1, 3], "the accent is in its letter's character");
            let pos = |run: usize, i: usize| ak::TextPosition { node: runs[run], character_index: i };
            assert_eq!(field.text_selection(), Some(&ak::TextSelection { anchor: pos(0, 1), focus: pos(1, 1) }));
            assert!(field.supports_action(ak::Action::SetTextSelection));
            // The caret at a line's end is on its line break
            t.get_mut(f).unwrap().text_selection = Some((2, 2));
            let u2 = t.to_accesskit(1.0, Vec2::ZERO);
            let field2 = &u2.nodes.iter().find(|(i, _)| *i == ak::NodeId(f.0)).unwrap().1;
            assert_eq!(field2.text_selection().map(|s| s.focus), Some(pos(0, 2)));
            // A screen reader's selection comes back in the field's characters
            let req = ak::ActionRequest { action: ak::Action::SetTextSelection, target_tree: ak::TreeId::ROOT, target_node: ak::NodeId(f.0), data: Some(ak::ActionData::SetTextSelection(ak::TextSelection { anchor: pos(1, 2), focus: pos(0, 0) })) };
            assert_eq!(t.text_runs().request(&req), Some(AccessRequest { target: f, action: AccessAction::SetTextSelection(6, 0) }));
            let click = ak::ActionRequest { action: ak::Action::Click, target_tree: ak::TreeId::ROOT, target_node: ak::NodeId(f.0), data: None };
            assert_eq!(t.text_runs().request(&click).map(|r| r.action), Some(AccessAction::Click));
        }

        #[test]
        fn a_fields_rows_as_drawn_give_its_runs_their_bounds_direction_and_characters() {
            let mut t = AccessTree::new();
            let f = Id::new("f");
            let n = t.node(f, AccessTree::ROOT, Role::MultilineTextInput, Rect::from_min_size(Vec2::ZERO, vec2(100.0, 40.0)));
            n.value = Some("ab\nce\u{0301}".into());
            n.text_selection = Some((0, 0));
            let rect = |x0: f32, y0: f32, x1: f32, y1: f32| Rect::from_min_max(vec2(x0, y0), vec2(x1, y1));
            n.text_rows = vec![
                TextRow { char_start: 0, rect: rect(10.0, 0.0, 20.0, 10.0), spans: vec![[10.0, 15.0], [15.0, 20.0]], rtl: false },
                // Right to left: its first character is drawn on the right
                TextRow { char_start: 3, rect: rect(10.0, 10.0, 22.0, 20.0), spans: vec![[16.0, 22.0], [10.0, 16.0], [10.0, 16.0]], rtl: true },
            ];
            let u = t.to_accesskit(2.0, vec2(1.0, 0.0));
            let get = |id: ak::NodeId| &u.nodes.iter().find(|(i, _)| *i == id).unwrap().1;
            let runs: Vec<ak::NodeId> = get(ak::NodeId(f.0)).children().to_vec();
            assert_eq!(runs.len(), 2, "a run a row");
            let (a, b) = (get(runs[0]), get(runs[1]));
            assert_eq!(a.value(), Some("ab\n"));
            assert_eq!(a.bounds(), Some(ak::Rect { x0: 22.0, y0: 0.0, x1: 42.0, y1: 20.0 }), "the row's, in the window's pixels");
            assert_eq!(a.text_direction(), Some(ak::TextDirection::LeftToRight));
            assert_eq!(a.character_positions(), Some(&[0.0, 10.0, 20.0][..]), "the line break at the row's end");
            assert_eq!(a.character_widths(), Some(&[10.0, 10.0, 0.0][..]));
            assert_eq!(b.character_lengths(), &[1, 3]);
            assert_eq!(b.text_direction(), Some(ak::TextDirection::RightToLeft));
            assert_eq!(b.character_positions(), Some(&[0.0, 12.0][..]), "from the right");
            assert_eq!(b.character_widths(), Some(&[12.0, 12.0][..]));
            // Rows that don't fit the text are left out: a run a line, in the field's bounds
            t.get_mut(f).unwrap().text_rows.pop();
            let u = t.to_accesskit(1.0, Vec2::ZERO);
            let get = |id: ak::NodeId| &u.nodes.iter().find(|(i, _)| *i == id).unwrap().1;
            let runs: Vec<ak::NodeId> = get(ak::NodeId(f.0)).children().to_vec();
            assert_eq!(get(runs[1]).value(), Some("ce\u{0301}"));
            assert_eq!(get(runs[1]).character_positions(), None);
        }

        #[test]
        fn a_cluster_too_long_for_a_length_goes_a_character_at_a_time() {
            let mut t = AccessTree::new();
            let f = Id::new("f");
            let n = t.node(f, AccessTree::ROOT, Role::TextInput, Rect::from_min_size(Vec2::ZERO, vec2(100.0, 20.0)));
            n.value = Some(format!("a{}", "\u{0301}".repeat(200)));
            n.text_selection = Some((201, 201));
            let u = t.to_accesskit(1.0, Vec2::ZERO);
            let field = &u.nodes.iter().find(|(i, _)| *i == ak::NodeId(f.0)).unwrap().1;
            let run = &u.nodes.iter().find(|(i, _)| *i == field.children()[0]).unwrap().1;
            assert_eq!(run.character_lengths().len(), 201);
            assert_eq!(run.character_lengths().iter().map(|&l| l as usize).sum::<usize>(), run.value().unwrap().len());
            assert_eq!(field.text_selection().map(|s| s.focus.character_index), Some(201), "the caret at the end");
        }

        /// The field's character offsets words start at in its runs, from `u`.
        fn word_start_offsets(u: &ak::TreeUpdate, field: Id, t: &AccessTree) -> Vec<usize> {
            let runs = t.text_runs();
            let get = |id: ak::NodeId| &u.nodes.iter().find(|(i, _)| *i == id).unwrap().1;
            get(ak::NodeId(field.0)).children().iter().flat_map(|&r| {
                let offsets = runs.runs[&r].1.clone();
                get(r).word_starts().iter().map(move |&w| offsets[w as usize]).collect::<Vec<_>>()
            }).collect()
        }

        #[test]
        fn a_fields_runs_say_where_words_start_as_moving_by_words_does() {
            let mut t = AccessTree::new();
            let f = Id::new("f");
            let text = "one two, three\n  four_5 (six)";
            let n = t.node(f, AccessTree::ROOT, Role::MultilineTextInput, Rect::from_min_size(Vec2::ZERO, vec2(200.0, 40.0)));
            n.value = Some(text.into());
            n.text_selection = Some((0, 0));
            let u = t.to_accesskit(1.0, Vec2::ZERO);
            let starts = word_start_offsets(&u, f, &t);
            assert_eq!(starts, vec![0, 4, 9, 17, 25]);
            // Ctrl+Left from each word's end, and from the text's end, lands on a word's start,
            // and every start is somewhere it lands
            let ends = [3, 7, 14, 23, 28, text.chars().count()];
            let landed: Vec<usize> = ends.iter().map(|&e| crate::widgets::prev_word(text, e)).collect();
            assert_eq!(landed, vec![0, 4, 9, 17, 25, 25]);
            // Each run counts its own characters
            let get = |id: ak::NodeId| &u.nodes.iter().find(|(i, _)| *i == id).unwrap().1;
            let runs = get(ak::NodeId(f.0)).children().to_vec();
            assert_eq!(get(runs[1]).word_starts(), &[2, 10], "the second line's, from its start");
        }

        #[test]
        fn a_line_too_long_for_one_run_goes_in_several_with_their_own_word_starts() {
            let mut t = AccessTree::new();
            let f = Id::new("f");
            // 100 words of five letters and a space: 600 characters on one line
            let text = "word ".repeat(100) + "end";
            let n = t.node(f, AccessTree::ROOT, Role::TextInput, Rect::from_min_size(Vec2::ZERO, vec2(200.0, 20.0)));
            n.value = Some(text.clone());
            n.text_selection = Some((503, 503));
            let u = t.to_accesskit(1.0, Vec2::ZERO);
            let get = |id: ak::NodeId| &u.nodes.iter().find(|(i, _)| *i == id).unwrap().1;
            let field = get(ak::NodeId(f.0));
            let runs = field.children().to_vec();
            assert_eq!(runs.iter().map(|&r| get(r).character_lengths().len()).collect::<Vec<_>>(), vec![255, 248]);
            let joined: String = runs.iter().map(|&r| get(r).value().unwrap().to_string()).collect();
            assert_eq!(joined, text);
            let starts = word_start_offsets(&u, f, &t);
            assert_eq!(starts, (0..=100).map(|w| w * 5).collect::<Vec<_>>(), "every word, in every run");
            // The caret at the end is in the last run, and comes back the same
            let sel = field.text_selection().unwrap();
            assert_eq!(sel.focus.node, runs[1]);
            let req = ak::ActionRequest { action: ak::Action::SetTextSelection, target_tree: ak::TreeId::ROOT, target_node: ak::NodeId(f.0), data: Some(ak::ActionData::SetTextSelection(*sel)) };
            assert_eq!(t.text_runs().request(&req).map(|r| r.action), Some(AccessAction::SetTextSelection(503, 503)));
            // Drawn: each run's bounds are its own characters', their places from its start
            let spans: Vec<[f32; 2]> = (0..503).map(|k| [k as f32 * 2.0, k as f32 * 2.0 + 2.0]).collect();
            t.get_mut(f).unwrap().text_rows = vec![TextRow { char_start: 0, rect: Rect::from_min_max(Vec2::ZERO, vec2(1006.0, 20.0)), spans, rtl: false }];
            let u = t.to_accesskit(1.0, Vec2::ZERO);
            let get = |id: ak::NodeId| &u.nodes.iter().find(|(i, _)| *i == id).unwrap().1;
            let runs = get(ak::NodeId(f.0)).children().to_vec();
            assert_eq!(get(runs[1]).bounds(), Some(ak::Rect { x0: 510.0, y0: 0.0, x1: 1006.0, y1: 20.0 }));
            assert_eq!(&get(runs[1]).character_positions().unwrap()[..2], &[0.0, 2.0]);
        }

        #[test]
        fn what_can_be_scrolled_into_view_stays_in_the_tree_and_says_so() {
            let mut t = AccessTree::new();
            let view = Id::new("view");
            t.node(view, AccessTree::ROOT, Role::ScrollView, Rect::from_min_size(Vec2::ZERO, vec2(100.0, 50.0)));
            let (scrolled, clipped, shown) = (Id::new("scrolled"), Id::new("clipped"), Id::new("shown"));
            let n = t.node(scrolled, view, Role::Button, Rect::from_min_size(vec2(0.0, 300.0), vec2(50.0, 20.0)));
            n.offscreen = true;
            n.scrolls_into_view = true;
            t.node(clipped, AccessTree::ROOT, Role::Button, Rect::from_min_size(vec2(900.0, 0.0), vec2(50.0, 20.0))).offscreen = true;
            t.node(shown, view, Role::Button, Rect::from_min_size(Vec2::ZERO, vec2(50.0, 20.0))).scrolls_into_view = true;
            let u = t.to_accesskit(1.0, Vec2::ZERO);
            let get = |id: Id| &u.nodes.iter().find(|(i, _)| *i == ak::NodeId(id.0)).unwrap().1;
            assert!(get(view).clips_children(), "the view says what's out of it");
            assert!(!get(scrolled).is_hidden(), "scrolled out, not hidden");
            assert!(get(scrolled).supports_action(ak::Action::ScrollIntoView));
            assert!(get(shown).supports_action(ak::Action::ScrollIntoView));
            assert!(get(clipped).is_hidden(), "nothing can bring it into view");
            assert!(!get(clipped).supports_action(ak::Action::ScrollIntoView));
        }

        #[test]
        fn a_screen_readers_requests_come_back_as_fabric_uis() {
            let req = |action, data| ak::ActionRequest { action, target_tree: ak::TreeId::ROOT, target_node: ak::NodeId(7), data };
            assert_eq!(AccessRequest::from_accesskit(&req(ak::Action::Click, None)), Some(AccessRequest { target: Id(7), action: AccessAction::Click }));
            assert_eq!(AccessRequest::from_accesskit(&req(ak::Action::SetValue, Some(ak::ActionData::Value("hi".into())))).map(|r| r.action), Some(AccessAction::SetValue("hi".into())));
            assert_eq!(AccessRequest::from_accesskit(&req(ak::Action::SetValue, Some(ak::ActionData::NumericValue(2.5)))).map(|r| r.action), Some(AccessAction::SetNumber(2.5)));
            assert_eq!(AccessRequest::from_accesskit(&req(ak::Action::ShowTooltip, None)), None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::{vec2, Vec2};

    fn rect() -> Rect {
        Rect::from_min_size(Vec2::ZERO, vec2(10.0, 10.0))
    }

    #[test]
    fn nodes_hang_under_their_parent_in_order_and_are_found_by_role_and_label() {
        let mut t = AccessTree::new();
        let panel = Id::new("panel");
        t.node(panel, AccessTree::ROOT, Role::Region, rect()).label = "Lights".into();
        t.node(Id::new("a"), panel, Role::Button, rect()).label = "Add".into();
        t.node(Id::new("b"), panel, Role::Button, rect()).label = "Remove".into();
        t.node(Id::new("c"), Id::new("nowhere"), Role::Label, rect()).label = "Loose".into();
        assert_eq!(t.get(panel).unwrap().children, vec![Id::new("a"), Id::new("b")]);
        assert_eq!(t.find(Role::Button, "Remove").unwrap().id, Id::new("b"));
        assert!(t.find(Role::Label, "Remove").is_none(), "the role must match too");
        assert_eq!(t.get(Id::new("c")).unwrap().parent, Some(AccessTree::ROOT), "an unknown parent is the window");
        assert_eq!(t.descendants(panel).len(), 2);
        assert!(t.is_within(Id::new("a"), panel) && !t.is_within(Id::new("c"), panel));
        assert_eq!(t.all(Role::Button).len(), 2);
    }

    #[test]
    fn nodes_made_after_a_point_are_dropped_with_their_places_under_their_parents() {
        let mut t = AccessTree::new();
        let panel = Id::new("panel");
        t.node(panel, AccessTree::ROOT, Role::Region, rect());
        t.node(Id::new("a"), panel, Role::Button, rect()).label = "Add".into();
        let len = t.len();
        t.node(Id::new("b"), panel, Role::Button, rect());
        t.node(Id::new("b1"), Id::new("b"), Role::Label, rect());
        t.node(Id::new("loose"), Id::new("nowhere"), Role::Label, rect());
        t.truncate(len);
        assert_eq!(t.len(), len);
        assert_eq!(t.get(panel).unwrap().children, vec![Id::new("a")]);
        assert_eq!(t.get(AccessTree::ROOT).unwrap().children, vec![panel]);
        assert!(t.get(Id::new("b")).is_none() && t.get(Id::new("b1")).is_none() && t.get(Id::new("loose")).is_none());
        // (Made again, they're found as new)
        t.node(Id::new("b"), panel, Role::Button, rect()).label = "Remove".into();
        assert_eq!(t.find(Role::Button, "Remove").unwrap().parent, Some(panel));
        t.truncate(0);
        assert_eq!(t.len(), 1, "the window stays");
    }

    #[test]
    fn a_widget_drawn_twice_is_one_node() {
        let mut t = AccessTree::new();
        t.node(Id::new("a"), AccessTree::ROOT, Role::Button, rect());
        t.node(Id::new("a"), AccessTree::ROOT, Role::Button, rect().translate(vec2(20.0, 0.0)));
        assert_eq!(t.nodes().len(), 2);
        assert_eq!(t.get(Id::new("a")).unwrap().rect.max.x, 30.0, "its rect covers both");
    }

    #[test]
    fn the_dump_shows_the_tree_indented_with_state() {
        let mut t = AccessTree::new();
        let g = Id::new("g");
        t.node(g, AccessTree::ROOT, Role::Group, rect());
        let n = t.node(Id::new("c"), g, Role::CheckBox, rect());
        n.label = "Shadows".into();
        n.toggled = Some(true.into());
        n.focused = true;
        assert_eq!(t.dump(), "Window\n  Group\n    CheckBox \"Shadows\" [focused] [checked]\n");
    }
}
