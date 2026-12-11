//! Trees: rows that open and close to show their children (Files' folders, the Git Controller's
//! changes), moved among with the keyboard as one widget.

use super::containers::OpenState;
use crate::access::{AccessAction, Role};
use crate::context::{CursorIcon, Id};
use crate::geom::{Color, Rect, vec2};
use crate::input::{InputEvent, Key};
use crate::ui::{Response, Sense, Ui};
use std::collections::HashMap;
use std::hash::Hash;

/// One visible item of a tree, as last drawn.
#[derive(Clone, Debug)]
struct TreeItem {
    id: Id,
    /// The item it's under (None at the top).
    parent: Option<Id>,
    has_children: bool,
    open: bool,
    selected: bool,
    label: String,
}

/// What a tree keeps between frames: the item the keyboard is on, and the items it showed.
#[derive(Default, Clone)]
pub(crate) struct TreeMemory {
    cursor: Option<Id>,
    last: Vec<TreeItem>,
    /// How tall it was last drawn (its items aren't measured until they're drawn).
    height: f32,
    /// Keys pressed after one that opened or closed an item, for the next frame.
    held: Vec<InputEvent>,
    /// What's been typed for type-ahead, and when the last of it was.
    typed: String,
    typed_at: f64,
}

/// How long after a letter typed the next is part of the same type-ahead (as in Web UI and
/// file managers); after it, typing starts afresh.
pub const TYPE_AHEAD_SECONDS: f64 = 1.0;

/// Type-ahead: `c` typed at `now` onto what `typed` holds from `typed_at`, and the item of
/// `labels` it goes to, `cur` the item the keyboard is on. Letters typed close together make one
/// prefix, matched from the item the keyboard is on (so "ca" stays on "cat"); the same letter
/// again and again goes on through the items starting with it; a pause starts afresh.
fn type_ahead(typed: &mut String, typed_at: &mut f64, c: char, now: f64, labels: &[&str], cur: Option<usize>) -> Option<usize> {
    if now - *typed_at > TYPE_AHEAD_SECONDS || now < *typed_at {
        typed.clear();
    }
    *typed_at = now;
    typed.extend(c.to_lowercase());
    let n = labels.len();
    if n == 0 {
        return None;
    }
    let first = typed.chars().next().unwrap_or(c);
    // (One letter, or one letter again and again: the next item starting with it)
    let (prefix, from) = if typed.chars().all(|t| t == first) { (first.to_string(), cur.map_or(0, |a| a + 1)) } else { (typed.clone(), cur.unwrap_or(0)) };
    (0..n).map(|k| (from + k) % n).find(|&k| labels[k].to_lowercase().starts_with(&prefix))
}

impl TreeMemory {
    /// The keyboard on no item, as it starts (the items shown are found again when drawn).
    pub(crate) fn at_rest(&self) -> bool {
        self.cursor.is_none()
    }

    /// Not drawn for a while: the items it showed go (they're found again when it's drawn),
    /// keeping the item the keyboard was on.
    pub(crate) fn trim(&mut self) {
        self.last = Vec::new();
        self.height = 0.0;
        self.held = Vec::new();
        self.typed = String::new();
    }
}

/// A tree being drawn: what its items need to know, and what they found.
struct TreeFrame {
    id: Id,
    focused: bool,
    cursor: Option<Id>,
    /// Chosen, activated and to be scrolled into view this frame, from the keyboard.
    select: Option<Id>,
    activate: Option<Id>,
    scroll: Option<Id>,
    /// What the items did: chosen and activated with the mouse.
    chosen: Option<Id>,
    activated: Option<Id>,
    /// The items open round the one being drawn, outermost first.
    parents: Vec<Id>,
    items: Vec<TreeItem>,
}

/// The trees being drawn, innermost last (a tree inside a tree's item has its own).
#[derive(Default)]
struct TreeStack(Vec<TreeFrame>);

/// Where the `TreeStack` is kept.
const TREE_STACK: Id = Id(0x00fa_b51c_7233_0001);

/// Whether the keyboard is on item `id` of the tree being drawn: the tree has focus and its
/// keyboard is on that item (as focus is on a widget outside a tree).
pub(crate) fn keyboard_on_item(ctx: &mut crate::context::Context, id: Id) -> bool {
    ctx.state::<TreeStack>(TREE_STACK).0.last().is_some_and(|f| f.focused && f.cursor == Some(id))
}

/// What `tree` returns.
pub struct TreeResponse<R> {
    /// The tree as one widget: it has focus while the keyboard moves among its items.
    pub response: Response,
    /// What the content closure returned.
    pub inner: R,
    /// The item chosen this frame (by a click or a key): its `tree_node`'s response id.
    pub selected: Option<Id>,
    /// The item activated this frame (a double-click, or Enter).
    pub activated: Option<Id>,
}

impl Ui<'_> {
    /// A tree of `tree_node`s drawn by `f`, as one stop in the Tab order. While it has focus,
    /// Up and Down move among the items shown, Right opens an item (or moves to its first
    /// child), Left closes it (or moves to its parent), Home and End go to the first and last,
    /// letters typed go to the item starting with them (letters typed within
    /// `TYPE_AHEAD_SECONDS` of each other make one name, the same letter again goes on to the
    /// next item starting with it), and Enter activates the item. The item
    /// moved to is chosen: its `tree_node` says it was clicked (`clicked()`), so an app that
    /// chooses items on a click chooses them from the keyboard too, and an activated item's
    /// says it was double-clicked. The item is scrolled into view in the scroll area the tree is in.
    ///
    /// For a screen reader it's a tree of items, each with its level, place among its siblings,
    /// and whether it's open and chosen.
    pub fn tree<R>(&mut self, id_source: impl Hash, label: &str, f: impl FnOnce(&mut Ui) -> R) -> TreeResponse<R> {
        let theme = self.theme().clone();
        let id = self.make_id(("tree_view", id_source));
        // (Taken, not copied, and put back at the end: it holds every item shown, with its name)
        let mut mem = self.ctx.take_state::<TreeMemory>(id);
        // (A disabled tree gives up focus and takes no keys, nor does one behind a dialog)
        let focused = self.ctx.has_focus(id) && self.enabled;
        let (mut select, mut activate) = (None, None);

        // The keyboard, among the items shown last frame (where it is now, as tall as it was)
        let was = Rect::from_min_size(self.cursor(), vec2(self.available_width(), mem.height));
        let held = std::mem::take(&mut mem.held);
        if focused && !mem.last.is_empty() && self.keys_reach(was) {
            let items = &mem.last;
            let n = items.len();
            let at = mem.cursor.and_then(|c| items.iter().position(|i| i.id == c));
            let mut to: Option<usize> = None;
            let (mut select_here, mut opened) = (false, false);
            let mut held_now = Vec::new();
            let set_open = |ui: &mut Ui, item: &TreeItem, open: bool| {
                let st = ui.ctx.state::<OpenState>(item.id);
                (st.known, st.open) = (true, open);
            };
            let m = self.modifiers();
            let plain = !(m.command || m.ctrl || m.alt);
            let now = self.ctx.input.time;
            // Each press in the order made, moving on from the last (two in one frame move two
            // items), the keys held from last frame first. Once one opens or closes an item, the
            // rest wait for the next frame, when its items are drawn as they are now.
            let fresh = self.take_events();
            let mut rest = Vec::with_capacity(fresh.len());
            for (e, new) in held.into_iter().map(|e| (e, false)).chain(fresh.into_iter().map(|e| (e, true))) {
                let typed = match &e {
                    InputEvent::Text(t) => t.chars().next().filter(|c| !c.is_whitespace()),
                    _ => None,
                };
                let ours = !new || typed.is_some() || match e {
                    // (With Alt, Ctrl or Command, the app's shortcuts: Alt+Left for back)
                    InputEvent::Key(Key::Down | Key::Up | Key::Home | Key::End | Key::Right | Key::Left | Key::Space | Key::Enter) => plain,
                    _ => false,
                };
                // (Typing is read for type-ahead, not taken)
                if new && (!ours || typed.is_some()) {
                    rest.push(e.clone());
                }
                if !ours {
                    continue;
                }
                if opened {
                    held_now.push(e);
                    continue;
                }
                let cur = to.or(at);
                // (Any other key ends what's typed for type-ahead)
                if typed.is_none() {
                    mem.typed.clear();
                }
                match e {
                    InputEvent::Key(Key::Down) => to = Some(cur.map_or(0, |a| (a + 1).min(n - 1))),
                    InputEvent::Key(Key::Up) => to = Some(cur.map_or(0, |a| a.saturating_sub(1))),
                    InputEvent::Key(Key::Home) => to = Some(0),
                    InputEvent::Key(Key::End) => to = Some(n - 1),
                    InputEvent::Key(Key::Right) => match cur {
                        Some(a) if items[a].has_children && !items[a].open => {
                            set_open(self, &items[a], true);
                            opened = true;
                        }
                        Some(a) if items[a].has_children && a + 1 < n && items[a + 1].parent == Some(items[a].id) => to = Some(a + 1),
                        Some(_) => {}
                        None => to = Some(0),
                    },
                    InputEvent::Key(Key::Left) => match cur {
                        Some(a) if items[a].has_children && items[a].open => {
                            set_open(self, &items[a], false);
                            opened = true;
                        }
                        Some(a) => to = items[a].parent.and_then(|p| items.iter().position(|i| i.id == p)).or(to),
                        None => to = Some(0),
                    },
                    InputEvent::Key(Key::Space) => select_here = true,
                    InputEvent::Key(Key::Enter) => activate = cur.map(|a| items[a].id).or(mem.cursor),
                    // Type-ahead: the item whose name starts with what's typed
                    _ => {
                        let Some(c) = typed else { continue };
                        let labels: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
                        if let Some(k) = type_ahead(&mut mem.typed, &mut mem.typed_at, c, now, &labels, cur) {
                            to = Some(k);
                        }
                    }
                }
            }
            self.give_back_events(rest);
            if let Some(t) = to {
                mem.cursor = Some(items[t].id);
                select = mem.cursor;
            }
            if select_here {
                select = mem.cursor;
            }
            if !held_now.is_empty() {
                mem.held = held_now;
                // (The next frame comes at once, for them)
                self.ctx.output.needs_repaint = true;
            }
        }

        // The items
        let start = self.cursor();
        let w = self.available_width();
        self.access_node(id, Rect::from_min_size(start, vec2(w, 0.0)), Role::Tree, label);
        self.ctx.state::<TreeStack>(TREE_STACK).0.push(TreeFrame { id, focused, cursor: mem.cursor, select, activate, scroll: select, chosen: None, activated: None, parents: Vec::new(), items: Vec::new() });
        let inner = self.with_access_parent(id, |ui| ui.push_id(id, f));
        let frame = self.ctx.state::<TreeStack>(TREE_STACK).0.pop().expect("the tree's own frame");
        let bottom = (self.cursor().y - theme.item_spacing.y).max(start.y + 1.0);
        let rect = Rect::from_min_max(start, vec2(start.x + w, bottom));

        // The tree as one widget, in the Tab order, behind its items
        let r = self.interact(rect, id, Sense::CLICK);
        if r.pressed {
            self.ctx.request_focus(id);
        }
        mem.cursor = frame.cursor;
        if !mem.cursor.is_some_and(|c| frame.items.iter().any(|i| i.id == c)) {
            // (Its item was hidden or removed: the chosen item, or the first, when focused)
            mem.cursor = frame.items.iter().find(|i| i.selected).map(|i| i.id).or_else(|| if focused { frame.items.first().map(|i| i.id) } else { None });
        }
        // Each item's place among its siblings
        let mut counts: HashMap<Option<Id>, u32> = HashMap::new();
        for i in &frame.items {
            *counts.entry(i.parent).or_default() += 1;
        }
        let mut seen: HashMap<Option<Id>, u32> = HashMap::new();
        for i in &frame.items {
            let k = seen.entry(i.parent).or_default();
            *k += 1;
            let total = counts[&i.parent];
            if let Some(n) = self.access_get(i.id) {
                n.position = Some((*k, total));
            }
        }
        let active = if self.ctx.has_focus(id) { mem.cursor } else { None };
        let node = self.access(&r, Role::Tree, label);
        node.rect = rect;
        node.active_descendant = active;
        mem.last = frame.items;
        mem.height = rect.height();
        *self.ctx.state::<TreeMemory>(id) = mem;
        TreeResponse { response: r, inner, selected: frame.select.or(frame.chosen), activated: frame.activate.or(frame.activated) }
    }

    /// One row of a tree: an arrow to open its children (when `has_children`) and a label that
    /// is drawn selected when `selected`. The returned response is the label's: act on
    /// `clicked()` to select (and `double_clicked` to open a file, say). Children are drawn by
    /// `children`, indented, while open. The open state is kept under `id_source` (see
    /// `Context::open_sections`).
    ///
    /// Inside a `tree`, the tree takes the keys (see `tree`). On its own, each row is a stop in
    /// the Tab order, and Right and Left open and close the focused row.
    pub fn tree_node(&mut self, id_source: impl Hash, label: &str, selected: bool, has_children: bool, default_open: bool, children: impl FnOnce(&mut Ui)) -> Response {
        let theme = self.theme().clone();
        let id = self.make_id(("tree", id_source));
        let tree = self.ctx.state::<TreeStack>(TREE_STACK).0.last().map(|f| (f.id, f.focused, f.cursor, f.select, f.activate, f.scroll, f.parents.last().copied(), f.parents.len() as u32 + 1));
        let mut open = self.open_state(id, default_open);
        let h = theme.row_height - 2.0;
        let row = self.allocate(vec2(f32::INFINITY, h));
        let arrow_w = h * 0.8;
        let arrow_rect = Rect::from_min_size(row.min, vec2(arrow_w, h));
        let label_rect = Rect::from_min_max(vec2(row.min.x + arrow_w, row.min.y), row.max);
        if has_children {
            let ar = self.interact(arrow_rect, id.with("arrow"), Sense::CLICK_NO_TAB);
            // From the keyboard on a focused row of its own: Right opens it, Left closes it
            // (Not while disabled: it gives up focus when the label is drawn, below)
            // (Nor behind a dialog or out of sight)
            let focused = tree.is_none() && self.ctx.has_focus(id) && self.enabled && self.keys_reach(row);
            let asked = self.take_access_request(id, |a| matches!(a, AccessAction::Expand | AccessAction::Collapse));
            let mut want = if ar.clicked {
                Some(!open)
            } else if asked == Some(AccessAction::Expand) {
                Some(true)
            } else if asked == Some(AccessAction::Collapse) {
                Some(false)
            } else {
                None
            };
            // (Each press in the order made: Right while it's shut, Left while it's open; the
            // others are left to the app)
            let m = self.modifiers();
            // (With Alt, Ctrl or Command, the app's shortcuts)
            if want.is_none() && focused && !(m.command || m.ctrl || m.alt) {
                let mut o = open;
                let mut events = self.take_events();
                events.retain(|e| {
                    let used = (*e == InputEvent::Key(Key::Right) && !o) || (*e == InputEvent::Key(Key::Left) && o);
                    if used {
                        o = !o;
                        want = Some(o);
                    }
                    !used
                });
                self.give_back_events(events);
            }
            if let Some(w) = want {
                open = w;
                let st = self.ctx.state::<OpenState>(id);
                (st.known, st.open) = (true, open);
            }
            if let (Some(t), true) = (tree, ar.pressed) {
                self.ctx.request_focus(t.0);
            }
            let a = theme.text_size * 0.45;
            let tri = Rect::from_min_size(arrow_rect.center() - vec2(a, a) * 0.5, vec2(a, a));
            let c = if ar.hovered { theme.strong_text } else { theme.weak_text };
            self.ctx.painter.triangle(self.layer, self.clip, tri, c, open);
        }
        let mut r = self.interact(label_rect, id, if tree.is_some() { Sense::CLICK_NO_TAB } else { Sense::CLICK });
        let mut current = false;
        if let Some((tree_id, focused, cursor, select, activate, scroll, _, _)) = tree {
            if r.pressed {
                self.ctx.request_focus(tree_id);
            }
            if select == Some(id) {
                r.clicked = true;
                r.changed = true;
            }
            if activate == Some(id) {
                r.double_clicked = true;
            }
            if scroll == Some(id) {
                self.scroll_to_rect(row);
            }
            current = focused && cursor == Some(id);
            if let Some(f) = self.ctx.state::<TreeStack>(TREE_STACK).0.last_mut() {
                if r.clicked && select != Some(id) {
                    f.cursor = Some(id);
                    f.chosen = Some(id);
                }
                if r.double_clicked && activate != Some(id) {
                    f.activated = Some(id);
                }
            }
        }
        let bg = if selected {
            theme.button_on.idle.bg
        } else if r.hovered {
            theme.header_bg
        } else {
            Color::TRANSPARENT
        };
        self.paint_rect(label_rect, bg, theme.radius);
        if current {
            self.paint_stroke(label_rect.expand(-1.0), theme.focus_ring, theme.radius, 1.0);
        }
        if r.hovered {
            self.set_cursor_icon(CursorIcon::PointingHand);
        }
        // (Ended with "…" when it's wider than its row)
        let (g, _) = self.layout_text_fitted(label, theme.text_size, label_rect.width() - 8.0);
        let color = if selected { theme.button_on.idle.text } else { theme.text };
        let saved = self.clip;
        self.clip = self.clip.intersect(&label_rect);
        self.paint_galley(vec2(label_rect.min.x + 4.0, label_rect.center().y - g.size.y * 0.5), &g, color);
        self.clip = saved;
        let depth = match tree {
            Some(t) => t.7,
            None => self.ctx.access.get(self.access_parent).and_then(|p| (p.role == Role::TreeItem).then_some(p.level.unwrap_or(1))).unwrap_or(0) + 1,
        };
        let node = self.access(&r, Role::TreeItem, label);
        node.selected = Some(selected);
        node.level = Some(depth);
        node.expanded = has_children.then_some(open);
        if let Some(f) = self.ctx.state::<TreeStack>(TREE_STACK).0.last_mut().filter(|_| tree.is_some()) {
            f.items.push(TreeItem { id, parent: tree.and_then(|t| t.6), has_children, open, selected, label: label.to_string() });
        }
        // (Shut with focus on a widget under it: the row has it, or the tree it's in)
        let to = tree.map_or(id, |t| t.0);
        self.section_body(id, to, has_children && open, |ui| {
            if tree.is_some()
                && let Some(f) = ui.ctx.state::<TreeStack>(TREE_STACK).0.last_mut() {
                    f.parents.push(id);
                }
            ui.with_access_parent(id, |ui| ui.push_id(id, |ui| ui.indent(children)));
            if tree.is_some()
                && let Some(f) = ui.ctx.state::<TreeStack>(TREE_STACK).0.last_mut() {
                    f.parents.pop();
                }
        });
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::Harness;
    use crate::input::{InputEvent, Modifiers};

    /// A folder tree: src (main.rs, lib.rs, widgets (list.rs)), docs (guide.md), README.md.
    struct Files {
        selected: String,
        opened: Option<String>,
    }

    fn files() -> Harness<'static, Files> {
        Harness::new_state(
            |ui, s: &mut Files| {
                ui.button("Before");
                ui.tree("files", "Files", |ui| {
                    let mut node = |ui: &mut Ui, name: &str, kids: bool, f: &mut dyn FnMut(&mut Ui, &mut Files)| {
                        let r = ui.tree_node(name, name, s.selected == name, kids, false, |ui| f(ui, s));
                        if r.clicked() {
                            s.selected = name.to_string();
                        }
                        if r.double_clicked {
                            s.opened = Some(name.to_string());
                        }
                    };
                    node(ui, "src", true, &mut |ui, s| {
                        for n in ["main.rs", "lib.rs"] {
                            let r = ui.tree_node(n, n, s.selected == n, false, false, |_| {});
                            if r.clicked() {
                                s.selected = n.to_string();
                            }
                        }
                        let r = ui.tree_node("widgets", "widgets", s.selected == "widgets", true, false, |ui| {
                            ui.tree_node("list.rs", "list.rs", false, false, false, |_| {});
                        });
                        if r.clicked() {
                            s.selected = "widgets".into();
                        }
                    });
                    node(ui, "docs", true, &mut |ui, _| {
                        ui.tree_node("guide.md", "guide.md", false, false, false, |_| {});
                    });
                    node(ui, "README.md", false, &mut |_, _| {});
                });
                ui.button("After");
            },
            Files { selected: String::new(), opened: None },
        )
    }

    fn sel<'a>(h: &'a Harness<'a, Files>) -> &'a str {
        &h.state().selected
    }

    #[test]
    fn the_tree_is_one_tab_stop_and_the_arrows_move_among_its_items() {
        let mut h = files();
        h.press(Key::Tab).press(Key::Tab);
        assert_eq!(h.focused().map(|n| n.role), Some(Role::Tree));
        h.press(Key::Down);
        assert_eq!(sel(&h), "docs", "the first key starts at the first item, then moves on");
        h.press(Key::Up);
        assert_eq!(sel(&h), "src");
        h.press(Key::Right);
        assert_eq!(h.get(Role::TreeItem, "src").expanded, Some(true), "Right opens it");
        h.get(Role::TreeItem, "main.rs");
        h.press(Key::Right);
        assert_eq!(sel(&h), "main.rs", "Right again goes to its first child");
        assert_eq!(h.get(Role::TreeItem, "main.rs").level, Some(2));
        h.press(Key::Down).press(Key::Down);
        assert_eq!(sel(&h), "widgets");
        h.press(Key::Left);
        assert_eq!(sel(&h), "src", "Left on a closed item goes to its parent");
        h.press(Key::Left);
        assert_eq!(h.get(Role::TreeItem, "src").expanded, Some(false), "Left closes an open one");
        assert!(h.query(Role::TreeItem, "main.rs").is_none());
        h.press(Key::End);
        assert_eq!(sel(&h), "README.md");
        h.press(Key::Home);
        assert_eq!(sel(&h), "src");
        let tree = h.get(Role::Tree, "Files");
        assert_eq!(tree.active_descendant, Some(h.get(Role::TreeItem, "src").id));
        h.press(Key::Tab);
        assert_eq!(h.focused().map(|n| n.label), Some("After".into()), "its items aren't tab stops");
    }

    #[test]
    fn enter_activates_and_letters_jump() {
        let mut h = files();
        h.click(Role::TreeItem, "docs");
        assert_eq!(sel(&h), "docs");
        assert_eq!(h.focused().map(|n| n.role), Some(Role::Tree), "a click gives the tree focus");
        h.type_text("r");
        assert_eq!(sel(&h), "README.md");
        // (After a pause, or "rs" is the name typed)
        h.pass_time(TYPE_AHEAD_SECONDS + 0.5);
        h.type_text("s");
        assert_eq!(sel(&h), "src", "round from the end");
        h.press(Key::Enter);
        assert_eq!(h.state().opened.as_deref(), Some("src"));
    }

    #[test]
    fn items_say_their_level_place_and_state() {
        let mut h = files();
        h.click(Role::TreeItem, "src");
        h.press(Key::Right);
        let src = h.get(Role::TreeItem, "src");
        assert_eq!((src.level, src.position, src.expanded, src.selected), (Some(1), Some((1, 3)), Some(true), Some(true)));
        let lib = h.get(Role::TreeItem, "lib.rs");
        assert_eq!((lib.level, lib.position, lib.selected), (Some(2), Some((2, 3)), Some(false)));
        assert_eq!(h.get(Role::TreeItem, "README.md").position, Some((3, 3)));
        assert!(h.tree().is_within(lib.id, src.id), "children hang under their parent");
    }

    #[test]
    fn a_tree_node_on_its_own_still_opens_from_the_keyboard() {
        let mut h = Harness::new_state(
            |ui, sel: &mut bool| {
                if ui.tree_node("a", "Folder", *sel, true, false, |ui| {
                    ui.tree_node("b", "File", false, false, false, |_| {});
                }).clicked() {
                    *sel = true;
                }
            },
            false,
        );
        h.press(Key::Tab);
        h.press(Key::Right);
        h.get(Role::TreeItem, "File");
        h.press(Key::Left);
        assert!(h.query(Role::TreeItem, "File").is_none());
        h.press(Key::Enter);
        assert!(*h.state());
    }

    #[test]
    fn a_tree_node_on_its_own_takes_right_and_left_in_the_order_pressed() {
        let mut h = Harness::new_state(
            |ui, keys: &mut u32| {
                ui.tree_node("a", "Folder", false, true, false, |ui| {
                    ui.tree_node("b", "File", false, false, false, |_| {});
                });
                if ui.shortcut(Modifiers::NONE, Key::Left) || ui.shortcut(Modifiers::NONE, Key::Right) {
                    *keys += 1;
                }
            },
            0,
        );
        h.press(Key::Tab);
        // Shut: Left isn't its, then Right opens it
        // (A frame takes every key it's given, not one: the widget's own order)
        h.ctx().whole_input = true;
        h.events(vec![InputEvent::Key(Key::Left), InputEvent::Key(Key::Right)], Modifiers::NONE);
        assert!(h.query(Role::TreeItem, "File").is_some(), "opened");
        assert_eq!(*h.state(), 1, "the Left went to the app");
        // Open: Left shuts it, then Right opens it again
        h.events(vec![InputEvent::Key(Key::Left), InputEvent::Key(Key::Right)], Modifiers::NONE);
        assert!(h.query(Role::TreeItem, "File").is_some(), "open again");
        assert_eq!(*h.state(), 1, "both its own");
    }

    #[test]
    fn a_tree_node_follows_how_the_app_opens_it_until_the_user_opens_or_shuts_it() {
        let mut h = Harness::new_state(
            |ui, open: &mut bool| {
                ui.tree_node("a", "Folder", false, true, *open, |ui| {
                    ui.tree_node("b", "File", false, false, false, |_| {});
                });
            },
            false,
        );
        assert!(h.query(Role::TreeItem, "File").is_none());
        *h.state_mut() = true;
        h.step();
        h.get(Role::TreeItem, "File");
        h.press(Key::Tab).press(Key::Left);
        assert!(h.query(Role::TreeItem, "File").is_none());
        *h.state_mut() = false;
        h.step();
        *h.state_mut() = true;
        h.step();
        assert!(h.query(Role::TreeItem, "File").is_none(), "shut by the user");
    }

    /// A tree of a folder and a file, drawn disabled when `.1` is false.
    fn gated() -> Harness<'static, (String, bool)> {
        Harness::new_state(
            |ui, s: &mut (String, bool)| {
                ui.add_enabled(s.1, |ui| {
                    let r = ui.tree("t", "Things", |ui| {
                        ui.tree_node("dir", "dir", s.0 == "dir", true, false, |ui| {
                            ui.tree_node("inner", "inner", false, false, false, |_| {});
                        });
                        ui.tree_node("file", "file", s.0 == "file", false, false, |_| {});
                    });
                    if let Some(id) = r.selected {
                        s.0 = if ui.ctx.access.get(id).is_some_and(|n| n.label == "file") { "file".into() } else { "dir".into() };
                    }
                });
                ui.add_enabled(s.1, |ui| {
                    ui.tree_node("alone", "Alone", false, true, false, |ui| {
                        ui.tree_node("kid", "Kid", false, false, false, |_| {});
                    });
                });
            },
            (String::new(), true),
        )
    }

    #[test]
    fn a_tree_disabled_takes_no_keys_even_on_the_frame_it_is_disabled() {
        let mut h = gated();
        h.click(Role::TreeItem, "dir");
        assert_eq!(h.state().0, "dir");
        h.state_mut().1 = false;
        // (A frame takes every key it's given, not one: the widget's own order)
        h.ctx().whole_input = true;
        h.events(vec![InputEvent::Key(Key::Right), InputEvent::Key(Key::Down)], Modifiers::NONE);
        assert_eq!(h.state().0, "dir", "the keys chose nothing");
        assert_eq!(h.get(Role::TreeItem, "dir").expanded, Some(false), "nor opened it");
        // A tree node on its own, focused when it's disabled
        h.state_mut().1 = true;
        h.focus(Role::TreeItem, "Alone");
        h.state_mut().1 = false;
        h.press(Key::Right);
        assert_eq!(h.get(Role::TreeItem, "Alone").expanded, Some(false));
    }

    #[test]
    fn a_screen_reader_cant_open_a_disabled_trees_items() {
        let mut h = gated();
        h.state_mut().1 = false;
        h.step();
        h.request(Role::TreeItem, "dir", AccessAction::Expand);
        h.request(Role::TreeItem, "Alone", AccessAction::Expand);
        assert_eq!(h.get(Role::TreeItem, "dir").expanded, Some(false));
        assert_eq!(h.get(Role::TreeItem, "Alone").expanded, Some(false));
        h.state_mut().1 = true;
        h.request(Role::TreeItem, "Alone", AccessAction::Expand);
        assert_eq!(h.get(Role::TreeItem, "Alone").expanded, Some(true), "enabled, it opens");
    }

    #[test]
    fn a_tree_scrolled_out_of_sight_takes_no_keys() {
        let mut h = Harness::new_state(
            |ui, sel: &mut usize| {
                ui.scroll_area("page", 200.0, |ui| {
                    ui.tree("t", "Short", |ui| {
                        for i in 0..3 {
                            if ui.tree_node(i, &format!("Item {i}"), *sel == i, false, false, |_| {}).clicked() {
                                *sel = i;
                            }
                        }
                    });
                    for k in 0..40 {
                        ui.label(&format!("Below {k}"));
                    }
                });
            },
            9,
        );
        h.click(Role::TreeItem, "Item 0");
        assert_eq!(*h.state(), 0);
        let view = h.get(Role::Tree, "Short").rect;
        h.scroll_at(view.center(), vec2(0.0, -400.0));
        h.step();
        assert!(h.query(Role::Tree, "Short").is_none_or(|n| n.offscreen), "scrolled away");
        h.press(Key::Down);
        assert_eq!(*h.state(), 0, "the keys chose nothing out of sight");
    }

    #[test]
    fn a_tree_node_behind_a_dialog_takes_no_keys() {
        let mut h = Harness::new_state(
            |ui, _: &mut ()| {
                ui.tree_node("a", "Folder", false, true, false, |ui| {
                    ui.tree_node("b", "File", false, false, false, |_| {});
                });
                let mut open = true;
                ui.dialog(&mut open, "Sure?", |ui| { ui.button("Yes"); });
            },
            (),
        );
        h.step();
        // Focus given to it behind the dialog, and a key in the same frame
        let id = h.get(Role::TreeItem, "Folder").id;
        h.ctx().request_focus(id);
        h.press(Key::Right);
        assert_eq!(h.get(Role::TreeItem, "Folder").expanded, Some(false));
    }

    #[test]
    fn the_item_moved_to_is_scrolled_into_view() {
        let mut h = Harness::new_state(
            |ui, sel: &mut usize| {
                ui.scroll_area("s", 100.0, |ui| {
                    ui.tree("long", "Long", |ui| {
                        for i in 0..60 {
                            if ui.tree_node(i, &format!("Item {i}"), *sel == i, false, false, |_| {}).clicked() {
                                *sel = i;
                            }
                        }
                    });
                });
            },
            0,
        );
        h.click(Role::TreeItem, "Item 0");
        assert!(h.get(Role::TreeItem, "Item 40").offscreen);
        h.press(Key::End);
        assert_eq!(*h.state(), 59);
        assert!(!h.get(Role::TreeItem, "Item 59").offscreen);
        h.press(Key::Home);
        assert!(!h.get(Role::TreeItem, "Item 0").offscreen);
    }

    #[test]
    fn presses_in_one_frame_each_move_the_keyboard() {
        let mut h = files();
        h.press(Key::Tab).press(Key::Tab);
        h.press(Key::Down);
        assert_eq!(sel(&h), "docs");
        // Two Ups in one frame (a key held down, a slow frame): two items up, none left over
        // (A frame takes every key it's given, not one: the widget's own order)
        h.ctx().whole_input = true;
        h.events(vec![InputEvent::Key(Key::Down), InputEvent::Key(Key::Up), InputEvent::Key(Key::Up)], Modifiers::NONE);
        assert_eq!(sel(&h), "src");
        h.events(vec![InputEvent::Key(Key::Down), InputEvent::Key(Key::Down)], Modifiers::NONE);
        assert_eq!(sel(&h), "README.md");
        assert_eq!(h.focused().map(|n| n.role), Some(Role::Tree));
    }

    #[test]
    fn presses_in_one_frame_count_in_the_order_made() {
        let keys = |ks: &[Key]| ks.iter().map(|k| InputEvent::Key(*k)).collect::<Vec<_>>();
        let mut h = files();
        h.click(Role::TreeItem, "src");
        // Up then Down from the first item: on the second (not Down then Up, back on the first)
        // (A frame takes every key it's given, not one: the widget's own order)
        h.ctx().whole_input = true;
        h.events(keys(&[Key::Up, Key::Down]), Modifiers::NONE);
        assert_eq!(sel(&h), "docs");
        // Down then Right opens the item moved to
        h.click(Role::TreeItem, "src");
        h.events(keys(&[Key::Down, Key::Right]), Modifiers::NONE);
        assert_eq!(sel(&h), "docs");
        assert_eq!(h.get(Role::TreeItem, "docs").expanded, Some(true));
        assert_eq!(h.get(Role::TreeItem, "src").expanded, Some(false));
        // Right twice on a closed item: opened, then on its first child, once that is drawn
        h.click(Role::TreeItem, "src");
        h.events(keys(&[Key::Right, Key::Right]), Modifiers::NONE);
        assert_eq!(h.get(Role::TreeItem, "src").expanded, Some(true));
        assert_eq!(sel(&h), "main.rs");
        // A letter then Enter activates the item the letter went to
        h.events(vec![InputEvent::Text("r".into()), InputEvent::Key(Key::Enter), InputEvent::Key(Key::Home)], Modifiers::NONE);
        assert_eq!(h.state().opened.as_deref(), Some("README.md"));
        assert_eq!(sel(&h), "src");
    }

    #[test]
    fn type_ahead_joins_letters_typed_close_together_and_cycles_one_letter_again() {
        let labels = ["Cargo.toml", "cat", "car", "Cow", "dog"];
        let (mut typed, mut at) = (String::new(), f64::NEG_INFINITY);
        let mut go = |c: char, now: f64, cur: Option<usize>| type_ahead(&mut typed, &mut at, c, now, &labels, cur);
        // One letter: the next item after the keyboard's starting with it
        assert_eq!(go('c', 0.0, Some(4)), Some(0));
        // A second letter soon after: the name typed, from the item the keyboard is on
        assert_eq!(go('a', 0.2, Some(0)), Some(0));
        assert_eq!(go('t', 0.4, Some(0)), Some(1), "\"cat\"");
        // After a pause, afresh
        assert_eq!(go('d', 0.4 + TYPE_AHEAD_SECONDS + 0.1, Some(1)), Some(4));
        // The same letter again and again goes on through the items starting with it
        let t = 10.0;
        assert_eq!(go('c', t, Some(4)), Some(0));
        assert_eq!(go('c', t + 0.1, Some(0)), Some(1));
        assert_eq!(go('c', t + 0.2, Some(1)), Some(2));
        assert_eq!(go('c', t + 0.3, Some(2)), Some(3), "case is ignored");
        // A name nothing starts with goes nowhere; a clock gone back starts afresh
        assert_eq!(go('x', t + 0.4, Some(3)), None);
        assert_eq!(go('d', t - 5.0, Some(3)), Some(4));
    }

    #[test]
    fn letters_typed_quickly_in_a_tree_go_to_the_item_named_by_them() {
        let mut h = Harness::new_state(
            |ui, sel: &mut String| {
                ui.tree("pets", "Pets", |ui| {
                    for name in ["cat", "car", "cow", "dog"] {
                        if ui.tree_node(name, name, *sel == name, false, false, |_| {}).clicked() {
                            *sel = name.to_string();
                        }
                    }
                });
            },
            String::new(),
        );
        h.click(Role::TreeItem, "dog");
        h.type_text("co");
        assert_eq!(h.state(), "cow", "both letters, not \"o\" alone");
        // A pause, then a letter on its own
        h.pass_time(TYPE_AHEAD_SECONDS + 0.5);
        h.type_text("d");
        assert_eq!(h.state(), "dog");
        // Another key between ends the name typed
        h.pass_time(TYPE_AHEAD_SECONDS + 0.5);
        h.type_text("c");
        assert_eq!(h.state(), "cat");
        h.press(Key::Down);
        assert_eq!(h.state(), "car");
        h.type_text("o");
        assert_eq!(h.state(), "car", "\"o\" on its own, not \"co\"");
    }

    /// Trees with ids made from data (`.1`, changing) and one the keyboard moved in, all
    /// drawn while `.0`.
    fn trees_from_data(ui: &mut Ui, s: &mut (bool, usize)) {
        if !s.0 {
            return;
        }
        for (name, id) in [("Files", 0), ("Preview", s.1 + 1)] {
            ui.tree(id, name, |ui| {
                for item in ["a", "b", "c"] {
                    ui.tree_node(item, &format!("{name} {item}"), false, false, false, |_| {});
                }
            });
        }
    }

    #[test]
    fn trees_not_drawn_for_a_while_keep_only_where_the_keyboard_was() {
        let mut h = Harness::new_state(trees_from_data, (true, 0));
        h.ctx().memory.forget_after = 8;
        h.press(Key::Tab);
        assert_eq!(h.focused().map(|n| n.label), Some("Files".to_string()));
        h.press(Key::Down).press(Key::Down);
        for n in 1..30 {
            h.state_mut().1 = n;
            h.step();
        }
        h.state_mut().0 = false;
        h.steps(40);
        let kept: Vec<&TreeMemory> = h.ctx().memory.data.values().filter_map(|v| v.downcast_ref::<TreeMemory>()).collect();
        assert_eq!(kept.len(), 1, "only the tree the keyboard moved in is kept");
        assert!(kept[0].last.is_empty(), "not the items it showed");
        h.state_mut().0 = true;
        h.step();
        if h.focused().map(|n| n.label) != Some("Files".to_string()) {
            h.press(Key::Tab);
        }
        // (From no item, Up would start at the first)
        h.press(Key::Up);
        assert_eq!(h.get(Role::Tree, "Files").active_descendant, Some(h.get(Role::TreeItem, "Files b").id), "the keyboard goes on from where it was");
    }

    #[test]
    fn keys_after_tab_in_one_frame_are_not_the_trees() {
        // Focus on the tree's first item; Tab then Down: Tab leaves for After, and Down is
        // After's (nothing), not the tree's
        let run = |together: bool| {
            let mut h = files();
            h.press(Key::Tab).press(Key::Tab);
            h.press(Key::Down);
            let before = sel(&h).to_string();
            assert!(!before.is_empty());
            let keys = vec![InputEvent::Key(Key::Tab), InputEvent::Key(Key::Down)];
            if together {
                h.events(keys, Modifiers::NONE);
            } else {
                for k in keys {
                    h.events(vec![k], Modifiers::NONE);
                }
            }
            h.steps(3);
            (sel(&h) == before, h.focused().map(|n| n.label))
        };
        assert_eq!(run(false), (true, Some("After".into())), "nothing chosen in the tree");
        assert_eq!(run(true), run(false), "in one frame as one frame each");
    }

    /// Every key in a tree taller than the scroll area it's in leaves the item moved to all in
    /// sight and the tree's active item, and the frames stop: Down and Up past what's in sight,
    /// End, Home, a letter, Right into a folder and Left out of it. (Its items are drawn where
    /// they are each frame, so the area is asked once, for where the item is.)
    #[test]
    fn every_key_keeps_the_item_moved_to_in_sight() {
        let mut h = Harness::new_state(
            |ui, sel: &mut String| {
                ui.scroll_area("s", 100.0, |ui| {
                    ui.tree("long", "Long", |ui| {
                        for i in 0..26 {
                            let name = format!("{} folder {i}", (b'a' + i as u8) as char);
                            let chosen = *sel == name;
                            let r = ui.tree_node(i, &name, chosen, true, i % 2 == 0, |ui| {
                                for j in 0..3 {
                                    let file = format!("file {i}.{j}");
                                    if ui.tree_node(j, &file, *sel == file, false, false, |_| {}).clicked() {
                                        *sel = file;
                                    }
                                }
                            });
                            if r.clicked() {
                                *sel = name;
                            }
                        }
                    });
                });
            },
            String::new(),
        );
        h.step();
        let tree = h.get(Role::Tree, "Long").id;
        h.ctx().request_focus(tree);
        let shown = |h: &mut Harness<String>, what: &str, want: &str| {
            let mut settled = false;
            for _ in 0..30 {
                if !h.step().needs_repaint {
                    settled = true;
                    break;
                }
            }
            assert!(settled, "{what}: still asking for frames 30 frames on");
            assert_eq!(h.state(), want, "{what}");
            let area = h.get(Role::ScrollView, "").rect;
            let item = h.get(Role::TreeItem, want);
            assert!(item.rect.min.y >= area.min.y - 0.5 && item.rect.max.y <= area.max.y + 0.5, "{what}: {want} isn't all in sight");
            assert_eq!(h.get(Role::Tree, "Long").active_descendant, Some(item.id), "{what}: {want} isn't the active item");
        };
        h.press(Key::Down);
        shown(&mut h, "Down", "a folder 0");
        let order = ["file 0.0", "file 0.1", "file 0.2", "b folder 1", "c folder 2", "file 2.0", "file 2.1", "file 2.2", "d folder 3"];
        for want in order {
            h.press(Key::Down);
            shown(&mut h, "Down", want);
        }
        for want in ["file 2.2", "file 2.1", "file 2.0", "c folder 2", "b folder 1", "file 0.2"] {
            h.press(Key::Up);
            shown(&mut h, "Up", want);
        }
        h.press(Key::End);
        shown(&mut h, "End", "z folder 25");
        h.press(Key::Home);
        shown(&mut h, "Home", "a folder 0");
        h.type_text("t");
        shown(&mut h, "t", "t folder 19");
        h.press(Key::Right);
        shown(&mut h, "Right opens it", "t folder 19");
        h.press(Key::Right);
        shown(&mut h, "Right", "file 19.0");
        h.press(Key::Left);
        shown(&mut h, "Left", "t folder 19");
        h.type_text("c");
        shown(&mut h, "c", "c folder 2");
    }

    #[test]
    fn a_triple_click_on_an_item_activates_it_once() {
        // (A triple click was two double clicks: the file was opened twice)
        let mut h = Harness::new_state(
            |ui, n: &mut (u32, u32)| {
                let t = ui.tree("files", "Files", |ui| ui.tree_node("main.rs", "main.rs", false, false, false, |_| {}).double_clicked);
                n.0 += t.inner as u32;
                n.1 += t.activated.is_some() as u32;
            },
            (0u32, 0u32),
        );
        let p = h.get(Role::TreeItem, "main.rs").rect.center();
        h.click_at(p).click_at(p).click_at(p);
        assert_eq!(*h.state(), (1, 1), "one double click, one activation");
    }

    /// A screen reader shuts a row of its own (not in a `tree`) while keyboard focus is on a row
    /// under it: focus goes to the row shut (never nowhere), and Tab goes on from there.
    #[test]
    fn shutting_a_row_with_focus_under_it_moves_focus_to_the_row() {
        let app = |ui: &mut Ui| {
            ui.button("Before");
            ui.tree_node("root", "Root", false, true, true, |ui| {
                ui.tree_node("kid", "Kid", false, false, false, |_| {});
            });
            ui.button("After");
        };
        let mut h = Harness::new(app);
        h.focus(Role::TreeItem, "Kid");
        assert_eq!(h.focused().map(|n| n.label), Some("Kid".to_string()));
        h.request(Role::TreeItem, "Root", AccessAction::Collapse);
        h.steps(3);
        assert!(h.query(Role::TreeItem, "Kid").is_none(), "shut");
        assert_eq!(h.focused().map(|n| n.label), Some("Root".to_string()));
        h.press(Key::Tab);
        assert_eq!(h.focused().map(|n| n.label), Some("After".to_string()));
        // In a tree, focus on a button under the row goes to the tree
        let mut h = Harness::new(|ui| {
            ui.tree("t", "Files", |ui| {
                ui.tree_node("root", "Root", false, true, true, |ui| {
                    ui.button("Inside");
                });
            });
            ui.button("After");
        });
        h.focus(Role::Button, "Inside");
        h.request(Role::TreeItem, "Root", AccessAction::Collapse);
        h.steps(3);
        assert!(h.query(Role::Button, "Inside").is_none(), "shut");
        assert_eq!(h.focused().map(|n| n.role), Some(Role::Tree));
    }
}
