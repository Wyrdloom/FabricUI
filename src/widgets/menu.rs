//! Menus: context menus (right-click, Shift+F10 or the menu key), a menu bar (File, Edit...,
//! reached with Alt or F10), submenus, check items, separators and shortcuts shown beside
//! items. One menu is open at a time; the keyboard moves within it as on the desktop (Up and
//! Down, Home and End, a letter to jump, Right into a submenu and Left out, Escape a level
//! back), and focus goes back to where it was when it closes.

use crate::access::{AccessAction, Role};
use crate::context::{Context, CursorIcon, Id};
use crate::geom::{Rect, Vec2, vec2};
use crate::input::{InputEvent, Key, Modifiers};
use crate::ui::{Direction, Response, Sense, Ui};

/// Where menus' shared state is kept, in the context's memory.
const RUNTIME: Id = Id(0x00fa_b51c_3e70_0001);
/// Room left of items' text for a check mark.
const GUTTER: f32 = 22.0;
/// The narrowest a menu is.
const MIN_WIDTH: f32 = 140.0;

/// An item, as the keyboard moves among them (from last frame's drawing).
#[derive(Clone, Debug)]
struct ItemInfo {
    id: Id,
    /// The id its text gives it (items with the same text are told apart by their order).
    base: Id,
    /// Its text's first letter, lower case, for typing to jump to it.
    first: Option<char>,
    enabled: bool,
    submenu: bool,
}

/// A menu's own state: its highlighted item and what it drew last frame.
#[derive(Default, Clone)]
struct LevelState {
    /// The highlighted item, by id: when items come and go, it's still the same command.
    hi: Option<Id>,
    items: Vec<ItemInfo>,
    /// As wide as its widest item wants, and as tall as it was.
    width: f32,
    size: Vec2,
    /// Opened from the keyboard: its first item is highlighted once it's known.
    want_first: bool,
    /// Drawn before (its items are known).
    drawn: bool,
    /// How tall its items were as last drawn (taller than the window, it scrolls), and frames
    /// in a row its size changed (`dialog::settle`).
    content: f32,
    resizes: u8,
    /// The frame it was last drawn: not drawn last frame (opened again), its items start from
    /// their top, not where the wheel left them.
    seen: Option<u64>,
    /// Where it was last drawn (a submenu's: the pointer heading there leaves it open).
    rect: Rect,
}

/// An open menu and its submenus.
#[derive(Default, Clone)]
struct MenuRoot {
    /// Where its top level opens.
    at: Vec2,
    /// The submenus open, by the item that opened each, from the top level down.
    chain: Vec<Id>,
    /// The level the keyboard is in (0: the top).
    key_depth: usize,
    /// Where focus goes when an item is chosen, and when Escape closes the top level (a menu
    /// bar's title).
    return_focus: Option<Id>,
    escape_focus: Option<Id>,
    /// Its levels' rects, this frame and last: a press outside them closes it.
    rects: Vec<Rect>,
    rects_prev: Vec<Rect>,
    /// The item the pointer came to, and when, waiting for it to rest there
    /// (`Theme::submenu_delay`) before its submenu opens, or before it's highlighted when the
    /// pointer came to it heading for another's submenu.
    pending: Option<(Id, f64)>,
}

/// Whether the pointer moving from `from` to `to` heads for submenu `sub`: `to` is in the
/// triangle between `from` and the submenu's near side, so the items it crosses on the way don't
/// close it.
fn aims_at(from: Vec2, to: Vec2, sub: Rect) -> bool {
    if !sub.is_positive() || sub.contains(from) || from == to {
        return false;
    }
    let x = if sub.min.x >= from.x { sub.min.x } else if sub.max.x <= from.x { sub.max.x } else { return false };
    let (a, b, c) = (from, vec2(x, sub.min.y), vec2(x, sub.max.y));
    let cross = |p: Vec2, q: Vec2, r: Vec2| (q.x - p.x) * (r.y - p.y) - (q.y - p.y) * (r.x - p.x);
    let (d1, d2, d3) = (cross(a, b, to), cross(b, c, to), cross(c, a, to));
    let neg = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
    let pos = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
    !(neg && pos)
}

/// A level being drawn.
struct LevelFrame {
    root: Id,
    level: Id,
    depth: usize,
    hi: Option<Id>,
    items: Vec<ItemInfo>,
    width: f32,
    /// The keyboard moved or acted on the highlight this frame: its item is scrolled into view.
    reveal: bool,
    /// Enter or Space for the highlighted item was held from an earlier frame (the menu wasn't
    /// drawn yet as it came): it was pressed with no command, Ctrl or Alt held, whatever is
    /// held now, so the item takes it as it was pressed.
    held_choice: bool,
}

/// A menu bar being drawn.
#[derive(Default)]
struct BarFrame {
    id: Id,
    /// Its menus' titles so far, and their menus' ids.
    titles: Vec<(Id, Id, Option<char>)>,
    /// A menu of it asked to move to the one before (-1) or after (1).
    moved: i32,
}

#[derive(Default)]
struct Runtime {
    /// The open menu (a context menu's or a menu bar's), if any, and the frame it was opened in.
    open: Option<Id>,
    opened: u64,
    stack: Vec<LevelFrame>,
    bar: Option<BarFrame>,
    /// Keys pressed after one that opened or closed a level (or moved along the bar), for the
    /// next frame, when the menu is drawn as it is now; and the frame they were held in.
    held: Vec<InputEvent>,
    held_at: u64,
    /// The widget that had focus when the open menu took it, and gets it back when the menu
    /// closes (a field's context menu): its focus is lent, not lost (`focus_lent_by`).
    lent_by: Option<Id>,
    /// The widget focus was given back to as the menu that borrowed it closed, and the focus
    /// generation then (`focus_returned_to`).
    returned: Option<(Id, u64)>,
    /// A menu bar focus went to from a widget (F10, Alt, a click on a title), and that widget:
    /// its focus is lent to the bar, until focus goes anywhere but the bar's titles and menus.
    bar_lent: Option<(Id, Id)>,
}

/// Whether widget `id`'s focus is lent to the open menu, which gives it back when it closes (a
/// field's own context menu): it keeps its selection, and doesn't count it as focus lost.
/// A menu bar it went to lends it too, until focus goes anywhere but the bar (F10 then Escape
/// keeps a field's selection, as desktop toolkits do).
pub(crate) fn focus_lent_by(ctx: &Context, id: Id) -> bool {
    ctx.memory
        .data
        .get(&RUNTIME)
        .and_then(|d| d.downcast_ref::<Runtime>())
        .is_some_and(|rt| (rt.open.is_some() && rt.lent_by == Some(id)) || rt.bar_lent.is_some_and(|(_, l)| l == id))
}

/// Focus moving from `from` to menu bar `bar`: lent by `from`.
fn lend_to_bar(ctx: &mut Context, bar: Id, from: Option<Id>) {
    rt(ctx).bar_lent = from.map(|f| (bar, f));
}

/// As focus comes to a menu bar from outside it: where it goes back to when it leaves the bar,
/// and the widget lending it (`lend_to_bar`). Where focus is, or, when it's in another open
/// menu (a field's context menu), where that one gives it back and the widget that lent it
/// that one: the menu closes as the bar takes focus, and its item is gone with it (2026-12-03:
/// F10, Alt and Alt with a letter sent focus back to the closed menu, so to nothing).
fn focus_for_bar(ctx: &Context) -> (Option<Id>, Option<Id>) {
    let focus = ctx.memory.focus;
    let rt = rt_ref(ctx);
    match rt.and_then(|rt| rt.open) {
        Some(o) if focus.is_some() && ctx.focus_in_menu(o) => {
            let back = ctx.memory.data.get(&o.with("menu_root")).and_then(|d| d.downcast_ref::<MenuRoot>()).and_then(|r| r.return_focus);
            (back, rt.and_then(|rt| rt.lent_by))
        }
        _ => (focus, focus),
    }
}

/// At the end of a frame: focus lent to a menu bar that has gone anywhere but its titles and
/// menus is no longer lent; gone back to the widget that lent it, it's given back
/// (`focus_returned_to`), not arriving.
fn end_bar_lending(ctx: &mut Context) {
    let Some((bar, lender)) = rt_ref(ctx).and_then(|rt| rt.bar_lent) else { return };
    let focus = ctx.memory.focus;
    let titles = ctx.memory.data.get(&bar).and_then(|d| d.downcast_ref::<BarState>()).map(|b| b.titles.clone()).unwrap_or_default();
    let open = rt_ref(ctx).and_then(|rt| rt.open).filter(|o| titles.iter().any(|(_, m, _)| m == o));
    let in_bar = focus.is_some_and(|f| titles.iter().any(|(t, _, _)| *t == f)) || open.is_some_and(|o| ctx.focus_in_menu(o));
    if in_bar {
        return;
    }
    rt(ctx).bar_lent = None;
    if focus == Some(lender) {
        let generation = ctx.memory.focus_generation();
        rt(ctx).returned = Some((lender, generation));
    } else {
        // (Gone to a toast's Dismiss, a screen reader moving it there: when the toast goes, focus
        // goes back to the widget that lent it, not to a title, which takes no focus; 2026-12-03:
        // it went to nothing)
        super::toast::menu_closed(ctx, |_, o| titles.iter().any(|(t, _, _)| *t == o), Some(lender));
    }
}

/// Whether focus on widget `id` was given back to it by the menu it lent it to, and hasn't
/// moved since: not focus arriving (a field doesn't select everything).
pub(crate) fn focus_returned_to(ctx: &mut Context, id: Id) -> bool {
    let generation = ctx.memory.focus_generation();
    ctx.memory.data.get(&RUNTIME).and_then(|d| d.downcast_ref::<Runtime>()).is_some_and(|rt| rt.returned == Some((id, generation)))
}

/// A menu bar's own state.
#[derive(Default, Clone)]
struct BarState {
    titles: Vec<(Id, Id, Option<char>)>,
    /// Where focus was before the keyboard came to the bar.
    return_focus: Option<Id>,
    /// The bar's place, as last drawn: a press on it doesn't close its open menu as a press
    /// outside would.
    rect: Rect,
}

fn rt_ref(ctx: &Context) -> Option<&Runtime> {
    ctx.memory.data.get(&RUNTIME).and_then(|d| d.downcast_ref::<Runtime>())
}

fn rt(ctx: &mut Context) -> &mut Runtime {
    ctx.state::<Runtime>(RUNTIME)
}

/// Whether widget `id`'s own menu is open (its `button_menu` or `context_menu`).
pub(crate) fn own_menu_open(ctx: &Context, id: Id) -> bool {
    rt_ref(ctx).and_then(|rt| rt.open).is_some_and(|open| open == id.with("button_menu") || open == id.with("context_menu"))
}

/// At the end of a frame: the open menu closes when it wasn't drawn (the widget it's for is no
/// longer drawn: it would otherwise pop up again where it was when that's drawn later). One
/// opened this frame after its place was drawn (the menu bar's keys) is drawn next frame. It
/// closes too when focus has gone outside it (a screen reader moving it, the app's
/// `request_focus`), as a press outside it closes it: focus stays where it went. Closed for not
/// being drawn with focus still in it, focus goes back as when it's closed (the app stopped
/// drawing a field's context menu: focus was left on the menu, then on nothing).
/// Keys held for the next frame go when that frame didn't take them, or no menu is open.
pub(crate) fn end_frame(ctx: &mut Context) {
    end_bar_lending(ctx);
    let frame = ctx.memory.frame;
    let Some(open) = ctx.memory.data.get(&RUNTIME).and_then(|d| d.downcast_ref::<Runtime>()).map(|rt| rt.open) else { return };
    let focus_in = open.map(|o| ctx.focus_in_menu(o));
    if let (Some(open), Some(focus_in)) = (open, focus_in) {
        let drawn = rt(ctx).opened == frame || ctx.memory.popup_rects.iter().any(|(id, _)| *id == open);
        if !drawn && focus_in && ctx.memory.focus.is_some() {
            ctx.close_menu(open, false);
        } else if !drawn || !focus_in {
            ctx.menu_gone_for_toasts(open);
            rt(ctx).open = None;
            rt(ctx).lent_by = None;
        }
    }
    let Some(rt) = ctx.memory.data.get_mut(&RUNTIME).and_then(|d| d.downcast_mut::<Runtime>()) else { return };
    if rt.open.is_none() || rt.held_at != frame {
        rt.held = Vec::new();
    }
}

/// A dialog opening: the open menu closes when focus is in it, or under a modal dialog (which
/// takes the keys and the pointer from it), focus going back to where it was before the menu,
/// so the dialog gives focus back there when it closes, not to an item gone with the menu.
pub(crate) fn close_for_dialog(ctx: &mut Context, modal: bool) {
    let Some(open) = ctx.memory.data.get(&RUNTIME).and_then(|d| d.downcast_ref::<Runtime>()).and_then(|rt| rt.open) else { return };
    if modal || ctx.focus_in_menu(open) {
        ctx.close_menu(open, false);
    }
}

fn root(ctx: &mut Context, id: Id) -> &mut MenuRoot {
    // (Kept apart from its top level's state, which has the menu's own id)
    ctx.state::<MenuRoot>(id.with("menu_root"))
}

/// The first enabled item from `from` on, going `dir` (1 or -1) and round.
fn step(items: &[ItemInfo], from: Option<usize>, dir: i32) -> Option<usize> {
    let n = items.len() as i32;
    if n == 0 {
        return None;
    }
    let start = match from {
        Some(i) => i as i32,
        None if dir > 0 => -1,
        None => n,
    };
    (1..=n).map(|k| (start + dir * k).rem_euclid(n) as usize).find(|&i| items[i].enabled)
}

/// Whether a menu's keyboard uses `e`: the arrows, Home and End, Escape, Tab, a character typed
/// (not a space), and Enter and Space with no command, Ctrl or Alt held (`plain`), which its
/// item takes, with the space Space typed (`space_typed`).
fn menu_key(e: &InputEvent, plain: bool) -> bool {
    match e {
        InputEvent::Key(Key::Down | Key::Up | Key::Home | Key::End | Key::Right | Key::Left | Key::Escape | Key::Tab) => true,
        InputEvent::Key(Key::Enter | Key::Space) => plain,
        InputEvent::Text(_) => typed_char(e).is_some() || (plain && space_typed(e)),
        _ => false,
    }
}

/// Whether `e` is the space the Space key typed: the item Space chooses takes it with the key,
/// or the field focus goes back to would type it.
fn space_typed(e: &InputEvent) -> bool {
    matches!(e, InputEvent::Text(t) if t == " ")
}

/// The character `e` typed, when it typed one (not a space).
fn typed_char(e: &InputEvent) -> Option<char> {
    match e {
        InputEvent::Text(t) if t.chars().count() == 1 => t.chars().next().filter(|c| !c.is_whitespace()),
        _ => None,
    }
}

/// Puts `e` with `to`, the key that typed a character going with it: taken from `to` when it
/// came first, or dropped when it comes later (`drop`).
fn keep_typed(e: InputEvent, to: &mut Vec<InputEvent>, from: &mut Vec<InputEvent>, drop: &mut Option<Key>) {
    if let Some(k) = typed_char(&e).and_then(Key::from_char) {
        match from.iter().rposition(|x| *x == InputEvent::Key(k)) {
            Some(i) => {
                from.remove(i);
            }
            None => *drop = Some(k),
        }
    }
    to.push(e);
}


/// What kind of item an entry is.
#[derive(Copy, Clone, PartialEq)]
enum ItemKind {
    Plain,
    Check(bool),
    Sub,
}

impl Context {
    /// Whether focus is in menu `root_id`: on it, one of its open levels, or an item of one (as
    /// last drawn, or drawn so far this frame), or a menu bar's title whose menu it is (pressed
    /// to close it). Nothing focused counts as in it (a press on a disabled item leaves
    /// nothing focused).
    fn focus_in_menu(&self, root_id: Id) -> bool {
        self.memory.focus.is_none_or(|f| self.in_menu(root_id, f))
    }

    /// Whether widget `f` is menu `root_id`, one of its open levels or an item of one, or a menu
    /// bar's title whose menu it is (`focus_in_menu`).
    fn in_menu(&self, root_id: Id, f: Id) -> bool {
        let get = |id: Id| self.memory.data.get(&id);
        let r = get(root_id.with("menu_root")).and_then(|d| d.downcast_ref::<MenuRoot>());
        if r.and_then(|r| r.escape_focus).is_some_and(|t| t == f && t.with("menu") == root_id) {
            return true;
        }
        let chain = r.map(|r| r.chain.clone()).unwrap_or_default();
        let in_level = |level: Id| {
            f == level || get(level).and_then(|d| d.downcast_ref::<LevelState>()).is_some_and(|l| l.items.iter().any(|it| it.id == f))
        };
        let drawing = get(RUNTIME).and_then(|d| d.downcast_ref::<Runtime>()).is_some_and(|rt| rt.stack.iter().any(|lf| lf.root == root_id && lf.items.iter().any(|it| it.id == f)));
        in_level(root_id) || chain.iter().any(|c| in_level(c.with("menu"))) || drawing
    }

    /// Menu `root_id` closing as focus went outside it (a screen reader moving it to a toast's
    /// Dismiss, say): the toast gives focus, when it goes, to where the menu would have (the
    /// widget that lent it focus, or else where it goes back to), not to its item gone with it.
    /// Called before it's closed.
    fn menu_gone_for_toasts(&mut self, root_id: Id) {
        let r = root(self, root_id).clone();
        let to = rt_ref(self).and_then(|rt| rt.lent_by).or(r.return_focus);
        // (A menu bar's title stays)
        super::toast::menu_closed(self, |ctx, o| Some(o) != r.escape_focus && ctx.in_menu(root_id, o), to);
    }

    /// Opens menu `root_id` at `at`, closing any other. From the keyboard, its first item is
    /// highlighted and focus shown.
    fn open_menu(&mut self, root_id: Id, at: Vec2, keyboard: bool, return_focus: Option<Id>, escape_focus: Option<Id>) {
        let frame = self.memory.frame;
        // (Focus taken from the widget it goes back to is lent, or still lent by it to the menu
        // this one replaces: a screen reader asking for the field's menu again)
        let open = rt(self).open;
        let still_lent = |ctx: &Self, r: Id| open.is_some_and(|o| ctx.focus_in_menu(o)) && rt_ref(ctx).is_some_and(|rt| rt.lent_by == Some(r));
        let lent_by = return_focus.filter(|r| self.memory.focus == Some(*r) || still_lent(self, *r));
        let rt = rt(self);
        rt.open = Some(root_id);
        rt.opened = frame;
        rt.lent_by = lent_by;
        *root(self, root_id) = MenuRoot { at, return_focus, escape_focus, ..Default::default() };
        let level = self.state::<LevelState>(root_id);
        level.hi = None;
        level.want_first = keyboard;
        // (The menu has the keys until an item does: the widget that opened it doesn't take
        // them first)
        self.request_focus(root_id);
        self.memory.focus_visible = keyboard;
    }

    /// Closes the open menu, focus going back to where it was (`escape`: as Escape at the top
    /// level leaves it).
    fn close_menu(&mut self, root_id: Id, escape: bool) {
        if rt(self).open != Some(root_id) {
            return;
        }
        rt(self).open = None;
        let r = root(self, root_id).clone();
        let to = if escape { r.escape_focus } else { r.return_focus };
        self.give_focus_back(to);
        let lent_by = rt(self).lent_by.take();
        if to.is_some() && to == lent_by {
            let generation = self.memory.focus_generation();
            rt(self).returned = to.map(|t| (t, generation));
        }
        self.memory.focus_claimed = true;
        if escape {
            self.memory.focus_visible = true;
        }
    }

    /// The open menu closes on a press outside its levels (and outside `also`).
    fn close_menu_on_press_outside(&mut self, root_id: Id, also: Rect) {
        // (A menu not open keeps no state: every widget given a context menu asks)
        if rt(self).open != Some(root_id) {
            return;
        }
        let r = root(self, root_id);
        r.rects_prev = std::mem::take(&mut r.rects);
        let pressed = self.input.primary.pressed || self.input.secondary.pressed;
        let Some(p) = self.input.pointer.filter(|_| pressed) else { return };
        let inside = root(self, root_id).rects_prev.iter().any(|r| r.contains(p)) || also.contains(p);
        if !inside {
            // Focus still in it goes back to the widget that lent it, as when it's closed (a
            // second right-click on a field, clear of its menu: the field's focus was left on the
            // menu gone, and its selection with it)
            let focus_in = self.focus_in_menu(root_id);
            rt(self).open = None;
            let lent_by = rt(self).lent_by.take();
            if focus_in && lent_by.is_some() {
                self.give_focus_back(lent_by);
                let generation = self.memory.focus_generation();
                rt(self).returned = lent_by.map(|t| (t, generation));
            }
        }
    }
}

impl Ui<'_> {
    /// A context menu for `response`'s widget, opened by a right-click on it, or Shift+F10 or the
    /// menu key while it has focus (or a screen reader asking): `f` places its items
    /// (`menu_item`, `menu_check`, `submenu`, `menu_separator`) while it's open. It closes when an
    /// item is chosen, on Escape, or on a press outside it; focus goes back to the widget (or to
    /// what had it). Returns what `f` returned, while open.
    pub fn context_menu<R>(&mut self, response: &Response, f: impl FnOnce(&mut Ui) -> R) -> Option<R> {
        let root_id = response.id.with("context_menu");
        self.ctx.close_menu_on_press_outside(root_id, Rect::NOTHING);
        let focusable = self.ctx.memory.focusable_now.contains(&response.id);
        let back = if focusable { Some(response.id) } else { self.ctx.memory.focus };
        if response.enabled {
            // (A screen reader is told it has one)
            if let Some(n) = self.ctx.access.get_mut(response.id) {
                n.context_menu = true;
            }
            let keyed = response.has_focus && (self.shortcut(Modifiers::SHIFT, Key::F10) || self.consume_key(Key::ContextMenu));
            let asked = self.take_access_request(response.id, |a| *a == AccessAction::ShowContextMenu).is_some();
            if keyed || asked {
                self.ctx.open_menu(root_id, vec2(response.rect.min.x, response.rect.max.y), true, back, back);
            } else if response.hovered && self.ctx.input.secondary.released && !self.secondary_dragged(response.id) {
                let at = self.ctx.input.pointer.unwrap_or(response.rect.center());
                self.ctx.open_menu(root_id, at, false, back, back);
            }
        }
        if rt(self.ctx).open != Some(root_id) {
            return None;
        }
        let at = root(self.ctx, root_id).at;
        Some(self.menu_level(root_id, root_id, 0, at, None, "", None, f))
    }

    /// A menu under `response`'s widget (a button), opened by a click on it, or Enter or Space while
    /// it has focus (its first item then highlighted), and closed by another: `f` places its items,
    /// as for `context_menu`. It closes when an item is chosen, on Escape, or on a press outside
    /// it. Returns what `f` returned, while open.
    pub fn button_menu<R>(&mut self, response: &Response, f: impl FnOnce(&mut Ui) -> R) -> Option<R> {
        let root_id = response.id.with("button_menu");
        // (A press on the button itself is its click's to close it: closed by the press, the click
        // would open it again)
        self.ctx.close_menu_on_press_outside(root_id, response.rect);
        if response.enabled && response.clicked() {
            if rt(self.ctx).open == Some(root_id) {
                self.ctx.close_menu(root_id, false);
            } else {
                let keyed = !self.ctx.input.primary.released;
                let back = Some(response.id);
                self.ctx.open_menu(root_id, vec2(response.rect.min.x, response.rect.max.y), keyed, back, back);
            }
        }
        let open = rt(self.ctx).open == Some(root_id);
        // (A screen reader is told it opens a menu, and whether it's open)
        if let Some(n) = self.ctx.access.get_mut(response.id) {
            n.expanded = Some(open);
        }
        if !open {
            return None;
        }
        let at = root(self.ctx, root_id).at;
        Some(self.menu_level(root_id, root_id, 0, at, None, "", None, f))
    }

    /// One level of a menu (the top one, or a submenu): its keys, then its items in a popup.
    /// A menu's level, at `at`. A submenu gives `left_end`, the x it ends at opened on its
    /// menu's left, where it goes when there's no room on the right.
    #[allow(clippy::too_many_arguments)]
    fn menu_level<R>(&mut self, root_id: Id, level: Id, depth: usize, at: Vec2, left_end: Option<f32>, label: &str, bar: Option<Id>, f: impl FnOnce(&mut Ui) -> R) -> R {
        let mut st = self.ctx.state::<LevelState>(level).clone();
        let mut hi = st.hi;
        let (mut focus_hi, mut reveal, mut held_choice) = (false, false, false);
        if st.want_first && !st.items.is_empty() {
            hi = step(&st.items, None, 1).map(|i| st.items[i].id);
            st.want_first = false;
            focus_hi = true;
        }
        // Focus put on one of its items from elsewhere (a screen reader): that item is
        // highlighted, the keys are in this level (closing a submenu open from another of its
        // items), and it's brought into view, so the keys move on from it and act on it
        // (2026-12-03: Down moved on from the item highlighted before, and Enter on one out of
        // view did nothing)
        if let Some(f) = self.ctx.memory.focus
            && hi != Some(f)
            && st.items.iter().any(|it| it.id == f)
        {
            hi = Some(f);
            let rs = root(self.ctx, root_id);
            rs.key_depth = depth;
            if rs.chain.get(depth) != Some(&f) {
                rs.chain.truncate(depth);
            }
            reveal = true;
        }
        // (Only while focus is in the menu: moved outside it, the keys and typing are for where
        // it went)
        if root(self.ctx, root_id).key_depth == depth && self.ctx.focus_in_menu(root_id) {
            let unknown = !st.drawn;
            let (moved, acted, chosen) = self.menu_keys(root_id, depth, bar, &st.items, &mut hi, unknown);
            focus_hi |= moved;
            reveal |= acted;
            held_choice = chosen;
        }
        if let Some(item) = hi.filter(|_| focus_hi) {
            self.ctx.memory.set_focus(Some(item));
            self.ctx.memory.focus_claimed = true;
            self.ctx.memory.focus_visible = true;
        }
        // Placed where it fits in the window, as it was last drawn. No taller than the window:
        // taller, its items scroll (2026-12-03: a long one ran past the window's bottom, the
        // keys moving to items out of sight)
        // (The whole window as far as it's known: this frame's root UIs begun so far may not
        // cover it)
        let window = self.ctx.window_rect();
        let (pad, margin) = (super::popup::POPUP_PAD, 4.0);
        let max_h = window.map_or(f32::INFINITY, |s| (s.height() - margin * 2.0 - pad * 2.0).max(self.theme().row_height));
        let scrolls = st.content > max_h + 0.5;
        let frame_no = self.ctx.memory.frame;
        let fresh = st.seen.is_none_or(|s| s + 1 < frame_no);
        // (Wider by its scrollbar when it scrolls, so its items are as wide)
        let w = st.width.max(MIN_WIDTH) + if scrolls { self.theme().scrollbar_width + 2.0 } else { 0.0 };
        let mut pos = at;
        if let Some(screen) = window {
            // (Kept in it across, at either side: opened from a widget scrolled partly out of
            // the window at its left, say; and down, opened from one above its top, 2026-12-03)
            // A submenu with no room on the right opens on its menu's left, so it never covers
            // its menu (the next click choosing an item there, 2026-12-03); with room on
            // neither side, on the roomier one, kept in the window below
            if let Some(left_end) = left_end
                && pos.x + w > screen.max.x
                && (left_end - w >= screen.min.x || left_end - screen.min.x > screen.max.x - pos.x)
            {
                pos.x = left_end - w;
            }
            pos.x = pos.x.min(screen.max.x - w).max(screen.min.x);
            if pos.y + st.size.y > screen.max.y {
                pos.y = screen.max.y - st.size.y;
            }
            pos.y = pos.y.max(screen.min.y);
        }
        let rect = Rect::from_min_size(pos, vec2(w, 0.0));
        self.access_node(level, rect, Role::Menu, label);
        rt(self.ctx).stack.push(LevelFrame { root: root_id, level, depth, hi, items: Vec::new(), width: 0.0, reveal: focus_hi || reveal, held_choice });
        let ((r, content), frame) = self.with_access_parent(level, |ui| ui.popup_ui_from(level, rect, at, |ui| super::dialog::scroll_capped(ui, level.with("scroll"), max_h, scrolls, fresh, f)));
        let lf = rt(self.ctx).stack.pop().expect("the level pushed above");
        self.set_access_rect(level, frame);
        let count = lf.items.len() as u32;
        for (i, item) in lf.items.iter().enumerate() {
            if let Some(n) = self.ctx.access.get_mut(item.id) {
                n.position = Some((i as u32 + 1, count));
            }
        }
        // Opened from the keyboard for the first time: its first item, now that it's known
        let mut hi = lf.hi;
        if st.want_first && hi.is_none() && !lf.items.is_empty() {
            hi = step(&lf.items, None, 1).map(|i| lf.items[i].id);
            st.want_first = false;
            if hi.is_some() {
                self.ctx.memory.set_focus(hi);
                self.ctx.memory.focus_visible = true;
            }
        }
        // The highlighted item is gone (the menu changed while open): nothing is highlighted, and
        // focus it had goes to the menu, so no other item takes its keys
        if let Some(h) = hi
            && !lf.items.iter().any(|it| it.id == h)
        {
            hi = None;
            if self.ctx.memory.focus == Some(h) {
                self.ctx.memory.set_focus(Some(level));
                self.ctx.memory.focus_claimed = true;
            }
        }
        // A submenu open from this level whose item is gone or disabled closes, and the keys come
        // back to this level when they were in that submenu or deeper
        let rs = root(self.ctx, root_id);
        if let Some(&opener) = rs.chain.get(depth)
            && !lf.items.iter().any(|it| it.id == opener && it.submenu && it.enabled)
        {
            rs.chain.truncate(depth);
            let keys_lost = rs.key_depth > depth;
            if keys_lost {
                rs.key_depth = depth;
            }
            if keys_lost && rt(self.ctx).open == Some(root_id) {
                hi = hi.filter(|&h| lf.items.iter().any(|it| it.id == h && it.enabled)).or_else(|| step(&lf.items, None, 1).map(|i| lf.items[i].id));
                self.ctx.memory.set_focus(Some(hi.unwrap_or(level)));
                self.ctx.memory.focus_visible = true;
            }
        }
        root(self.ctx, root_id).rects.push(frame);
        // (Placed by the size it had last frame: drawn again when that changed, so it's placed
        // by the size it has now, scrolling when it's become too tall)
        let (again, resizes) = super::dialog::settle(st.size, frame.size(), st.resizes);
        self.ctx.output.needs_repaint |= again || super::dialog::scrolls_changed(content, max_h, scrolls);
        self.ctx.output.settling |= again;
        *self.ctx.state::<LevelState>(level) = LevelState { hi, items: lf.items, width: lf.width, size: frame.size(), want_first: st.want_first, drawn: true, content, resizes, seen: Some(frame_no), rect: frame };
        r
    }

    /// A level's keys, while the keyboard is in it. Returns whether the highlight moved (so
    /// focus follows it), and whether a key moved or acted on it (Enter, Space, Right into its
    /// submenu), so it's scrolled into view: a menu's keys act on its highlighted item whether
    /// or not the wheel scrolled it out of view, as desktop menus do (2026-12-03: Enter did
    /// nothing on one scrolled away); and whether the Enter or Space left for the item was held
    /// from an earlier frame (`LevelFrame::held_choice`). `unknown`: it's drawn for the first
    /// time, its items not yet known.
    fn menu_keys(&mut self, root_id: Id, depth: usize, bar: Option<Id>, items: &[ItemInfo], hi_id: &mut Option<Id>, unknown: bool) -> (bool, bool, bool) {
        // (Nothing behind an open modal dialog, or disabled)
        if !self.takes_keys() {
            return (false, false, false);
        }
        let frame = self.ctx.memory.frame;
        let m = self.ctx.input.modifiers;
        let plain = !(m.command || m.ctrl || m.alt);
        let mut at = hi_id.and_then(|h| items.iter().position(|it| it.id == h));
        let (mut moved, mut left, mut acted, mut held_choice) = (false, false, false, false);
        // Each press in the order made, moving on from the last (two Downs in one frame move
        // two items), the keys held from last frame first. Once one opens or closes a level (or
        // moves along the bar), the rest wait for the next frame, when the menu is drawn as it is
        // then (`hold`); once one is the item's (Enter) or closes the menu (Escape), the rest are
        // left for this frame, the item's and then the app's (`pass`).
        let held = std::mem::take(&mut rt(self.ctx).held);
        let fresh = self.take_events();
        let (mut rest, mut hold) = (Vec::with_capacity(fresh.len()), Vec::new());
        let (mut holding, mut passing) = (unknown, false);
        let (mut drop, mut drop_space, mut space_before) = (None, false, false);
        for (e, new) in held.into_iter().map(|e| (e, false)).chain(fresh.into_iter().map(|e| (e, true))) {
            // (The key that typed a character taken is taken with it, and the space Space typed
            // with the Space the item takes)
            if let Some(k) = drop
                && e == InputEvent::Key(k)
            {
                drop = None;
                continue;
            }
            if drop_space && space_typed(&e) {
                drop_space = false;
                continue;
            }
            let ours = !new || menu_key(&e, plain);
            if passing || !ours {
                rest.push(e);
                continue;
            }
            if holding {
                if new {
                    keep_typed(e, &mut hold, &mut rest, &mut drop);
                } else {
                    hold.push(e);
                }
                continue;
            }
            match e {
                InputEvent::Key(Key::Down) => at = step(items, at, 1),
                InputEvent::Key(Key::Up) => at = step(items, at, -1),
                InputEvent::Key(Key::Home) => at = step(items, None, 1),
                InputEvent::Key(Key::End) => at = step(items, None, -1),
                // (Tab doesn't leave an open menu)
                InputEvent::Key(Key::Tab) => continue,
                InputEvent::Key(k @ (Key::Enter | Key::Space)) => {
                    // (Its space, when it came after it; one before it was taken already)
                    drop_space = k == Key::Space && !std::mem::take(&mut space_before);
                    rest.push(e);
                    passing = true;
                    acted = at.is_some();
                    held_choice = !new;
                    continue;
                }
                InputEvent::Key(Key::Right) => {
                    let sub = at.and_then(|i| items.get(i)).filter(|it| it.submenu && it.enabled).map(|it| it.id);
                    if let Some(item) = sub {
                        let r = root(self.ctx, root_id);
                        r.chain.truncate(depth);
                        r.chain.push(item);
                        r.key_depth = depth + 1;
                        self.ctx.state::<LevelState>(item.with("menu")).want_first = true;
                        (holding, acted) = (true, true);
                    } else if bar.is_some()
                        && depth == 0
                        && let Some(b) = rt(self.ctx).bar.as_mut()
                    {
                        b.moved = 1;
                        holding = true;
                    }
                    continue;
                }
                InputEvent::Key(Key::Left | Key::Escape) if depth > 0 => {
                    // Back to the item that opened this level
                    let r = root(self.ctx, root_id);
                    let opener = r.chain.get(depth - 1).copied();
                    r.chain.truncate(depth - 1);
                    r.key_depth = depth - 1;
                    self.ctx.memory.set_focus(opener);
                    self.ctx.memory.focus_visible = true;
                    (left, holding) = (true, true);
                    continue;
                }
                InputEvent::Key(Key::Left) => {
                    if bar.is_some()
                        && let Some(b) = rt(self.ctx).bar.as_mut()
                    {
                        b.moved = -1;
                        holding = true;
                    }
                    continue;
                }
                InputEvent::Key(Key::Escape) => {
                    self.ctx.close_menu(root_id, true);
                    (left, passing) = (true, true);
                    continue;
                }
                // A letter jumps to the next item starting with it
                _ => {
                    space_before |= space_typed(&e);
                    let Some(c) = typed_char(&e).and_then(|c| c.to_lowercase().next()) else { continue };
                    if new {
                        keep_typed(e, &mut Vec::new(), &mut rest, &mut drop);
                    }
                    let n = items.len();
                    let start = at.map_or(0, |i| i + 1);
                    match (0..n).map(|k| (start + k) % n).find(|&i| items[i].enabled && items[i].first == Some(c)) {
                        Some(i) => at = Some(i),
                        None => continue,
                    }
                }
            }
            moved = true;
        }
        self.give_back_events(rest);
        if !hold.is_empty() {
            let rt = rt(self.ctx);
            (rt.held, rt.held_at) = (hold, frame);
            // (The next frame comes at once, for them)
            self.ctx.output.needs_repaint = true;
        }
        if moved {
            *hi_id = at.map(|i| items[i].id);
        }
        // (A level closed keeps the focus it gave)
        (moved && !left, (moved || acted) && !left, held_choice)
    }

    /// An entry of the menu being drawn: its response, and whether its submenu is open.
    fn menu_entry(&mut self, text: &str, shortcut: Option<&str>, kind: ItemKind) -> (Response, bool) {
        let theme = self.theme().clone();
        let frame = rt(self.ctx).stack.last().map(|f| (f.root, f.level, f.depth, f.hi));
        let reveal = rt(self.ctx).stack.last().is_some_and(|f| f.reveal);
        let held_choice = rt(self.ctx).stack.last().is_some_and(|f| f.held_choice);
        let galley = self.layout_text(text, theme.text_size, None);
        let keys = shortcut.map(|s| self.layout_text(s, theme.text_size, None));
        let arrow = if kind == ItemKind::Sub { 16.0 } else { 0.0 };
        let want = GUTTER + galley.size.x + keys.as_ref().map_or(0.0, |k| 28.0 + k.size.x) + arrow + theme.button_padding.x * 2.0;
        let rect = self.allocate(vec2(f32::INFINITY, theme.row_height));
        let (root_id, level, depth, mut hi) = frame.unwrap_or((Id::default(), self.id, 0, None));
        let in_menu = frame.is_some();
        // An item's id comes from its text (and how many before it have the same), not its place:
        // an item added or removed above another while the menu is open doesn't hand it focus
        let base = level.with(("item", text));
        let id = if in_menu {
            let same = rt(self.ctx).stack.last().map_or(0, |f| f.items.iter().filter(|it| it.base == base).count());
            base.with(same)
        } else {
            self.next_id()
        };
        let mut r = self.interact(rect, id, Sense::CLICK_NO_TAB);
        // Enter or Space on the highlighted item act on it when the wheel scrolled it out of view
        // too (`interact` presses only one in view), and it's brought back into view below. One
        // held from an earlier frame acts as it was pressed, with no command, Ctrl or Alt,
        // whatever is held now (2026-12-03: Ctrl pressed after it, held as the menu was first
        // drawn, cancelled it)
        if in_menu && r.enabled && r.has_focus && hi == Some(id) && !r.clicked && (held_choice || self.hidden(rect)) {
            let mut take = |k| if held_choice { self.consume_key(k) } else { self.consume_plain_key(k) };
            if take(Key::Enter) || take(Key::Space) {
                r.clicked = true;
            }
        }
        let mut sub_open = in_menu && kind == ItemKind::Sub && root(self.ctx, root_id).chain.get(depth) == Some(&id);
        if in_menu && r.enabled {
            // The pointer moving onto an item highlights it, closing another's submenu, and its
            // own submenu opens once the pointer rests on it a moment. Heading for the submenu open
            // from another item, the items crossed on the way leave it open (unless the pointer
            // rests on one).
            let (now, delay) = (self.ctx.input.time, self.ctx.theme.submenu_delay);
            let moved = self.ctx.prev_pointer != self.ctx.input.pointer || self.ctx.input.primary.pressed;
            if r.hovered && moved {
                let other = root(self.ctx, root_id).chain.get(depth).copied().filter(|&o| o != id);
                let sub = other.map_or(Rect::NOTHING, |o| self.ctx.state::<LevelState>(o.with("menu")).rect);
                let aiming = matches!((self.ctx.prev_pointer, self.ctx.input.pointer), (Some(a), Some(b)) if aims_at(a, b, sub));
                let rs = root(self.ctx, root_id);
                if aiming || (kind == ItemKind::Sub && !sub_open) {
                    if rs.pending.is_none_or(|(p, _)| p != id) {
                        rs.pending = Some((id, now));
                    }
                } else {
                    rs.pending = None;
                }
                if !aiming {
                    hi = Some(id);
                    rs.key_depth = depth;
                    if other.is_some() {
                        rs.chain.truncate(depth);
                        // (The submenu was drawn open this frame, before this item: drawn again closed)
                        self.ctx.output.needs_repaint = true;
                    }
                    self.ctx.memory.set_focus(Some(id));
                    self.ctx.memory.focus_claimed = true;
                }
            }
            // Rested on: highlighted, and its submenu opened
            if r.hovered
                && let Some((p, since)) = root(self.ctx, root_id).pending
                && p == id
            {
                let waited = now - since;
                if waited >= delay || waited < 0.0 {
                    let rs = root(self.ctx, root_id);
                    rs.pending = None;
                    rs.key_depth = depth;
                    let closed = rs.chain.get(depth).is_some_and(|&o| o != id);
                    if closed {
                        rs.chain.truncate(depth);
                    }
                    if kind == ItemKind::Sub && rs.chain.get(depth) != Some(&id) {
                        rs.chain.push(id);
                    }
                    self.ctx.output.needs_repaint |= closed;
                    sub_open = kind == ItemKind::Sub;
                    hi = Some(id);
                    self.ctx.memory.set_focus(Some(id));
                    self.ctx.memory.focus_claimed = true;
                } else {
                    self.ctx.request_repaint_after(delay - waited);
                }
            }
            if kind == ItemKind::Sub {
                let expand = self.take_access_request(id, |a| *a == AccessAction::Expand).is_some();
                let collapse = self.take_access_request(id, |a| *a == AccessAction::Collapse).is_some();
                if expand || r.clicked {
                    let keyed = !self.ctx.input.primary.released;
                    let rs = root(self.ctx, root_id);
                    rs.chain.truncate(depth);
                    rs.chain.push(id);
                    sub_open = true;
                    hi = Some(id);
                    if keyed {
                        rs.key_depth = depth + 1;
                        self.ctx.state::<LevelState>(id.with("menu")).want_first = true;
                    }
                } else if collapse && sub_open {
                    // As Left or Escape in the submenu: back to this item, the keys with this level
                    let rs = root(self.ctx, root_id);
                    rs.chain.truncate(depth);
                    rs.key_depth = depth;
                    sub_open = false;
                    hi = Some(id);
                    self.ctx.memory.set_focus(Some(id));
                    self.ctx.memory.focus_claimed = true;
                    self.ctx.memory.focus_visible = true;
                }
            } else if r.clicked {
                self.ctx.close_menu(root_id, false);
            }
        }
        // Highlighted from the keyboard: brought into view in a menu that scrolls (drawn again
        // where it scrolled to)
        if in_menu && reveal && hi == Some(id) && (rect.min.y < self.clip.min.y || rect.max.y > self.clip.max.y) {
            self.scroll_to_rect(rect);
            self.ctx.output.needs_repaint = true;
        }
        // Drawn: highlighted, a check mark, its text, its shortcut at the right, an arrow
        let lit = r.enabled && if in_menu { hi == Some(id) || sub_open } else { r.hovered };
        if lit {
            self.paint_rect(rect, theme.button_on.idle.bg, theme.radius);
        }
        let color = if !r.enabled { theme.weak_text } else if lit { theme.button_on.idle.text } else { theme.text };
        let cy = rect.center().y;
        if let ItemKind::Check(on) = kind {
            let b = Rect::from_min_size(vec2(rect.min.x + 5.0, cy - 6.0), vec2(12.0, 12.0));
            self.paint_stroke(b, color, theme.radius * 0.6, 1.0);
            if on {
                self.paint_rect(b.expand(-3.0), color, theme.radius * 0.4);
            }
        }
        let x = rect.min.x + GUTTER;
        self.paint_galley(vec2(x, cy - galley.size.y * 0.5), &galley, color);
        if let Some(k) = &keys {
            let kc = if lit { color } else { theme.weak_text };
            self.paint_galley(vec2(rect.max.x - theme.button_padding.x - arrow - k.size.x, cy - k.size.y * 0.5), k, kc);
        }
        if kind == ItemKind::Sub {
            let a = theme.text_size * 0.4;
            self.paint_arrow(Rect::from_min_size(vec2(rect.max.x - theme.button_padding.x - a, cy - a * 0.5), vec2(a * 0.6, a)), color, false);
        }
        if r.hovered && r.enabled {
            self.set_cursor_icon(CursorIcon::PointingHand);
        }
        let role = if matches!(kind, ItemKind::Check(_)) { Role::MenuItemCheckBox } else { Role::MenuItem };
        let node = self.access(&r, role, text);
        node.shortcut = shortcut.map(str::to_string);
        if let ItemKind::Check(on) = kind {
            node.toggled = Some(on.into());
        }
        if kind == ItemKind::Sub {
            node.expanded = Some(sub_open);
        }
        if let Some(f) = rt(self.ctx).stack.last_mut() {
            f.hi = hi;
            f.width = f.width.max(want);
            f.items.push(ItemInfo { id, base, first: text.chars().next().and_then(|c| c.to_lowercase().next()), enabled: r.enabled, submenu: kind == ItemKind::Sub });
        }
        // (A submenu's item isn't chosen: it opens)
        if kind == ItemKind::Sub {
            r.clicked = false;
        }
        (r, sub_open)
    }

    /// An item of the menu being drawn: act on `clicked()`, which also closes the menu. Disabled
    /// with `add_enabled`.
    pub fn menu_item(&mut self, text: &str) -> Response {
        self.menu_entry(text, None, ItemKind::Plain).0
    }

    /// `menu_item` with its keyboard shortcut shown at its right ("Ctrl+S"), and told to screen
    /// readers. (Taking the shortcut is the app's: `Ui::shortcut`.)
    pub fn menu_item_shortcut(&mut self, text: &str, shortcut: &str) -> Response {
        self.menu_entry(text, Some(shortcut), ItemKind::Plain).0
    }

    /// An item that's checked or not; choosing it flips `value` (and closes the menu).
    pub fn menu_check(&mut self, value: &mut bool, text: &str) -> Response {
        let mut r = self.menu_entry(text, None, ItemKind::Check(*value)).0;
        if r.clicked {
            *value = !*value;
            r.changed = true;
            if let Some(n) = self.access_get(r.id) {
                n.toggled = Some((*value).into());
            }
        }
        r
    }

    /// A line between groups of items.
    pub fn menu_separator(&mut self) {
        self.separator();
    }

    /// An item opening a submenu of the items `f` places: opened by pointing at it, clicking
    /// it, Enter, or Right (Left or Escape go back). Returns what `f` returned, while open.
    pub fn submenu<R>(&mut self, text: &str, f: impl FnOnce(&mut Ui) -> R) -> Option<R> {
        let frame = rt(self.ctx).stack.last().map(|f| (f.root, f.depth));
        let (r, open) = self.menu_entry(text, None, ItemKind::Sub);
        let (root_id, depth) = frame?;
        if !open || !r.enabled || rt(self.ctx).open != Some(root_id) {
            return None;
        }
        let pad = 4.0;
        let at = vec2(r.rect.max.x + pad, r.rect.min.y - pad);
        let left_end = r.rect.min.x - pad;
        let level = r.id.with("menu");
        Some(self.with_access_parent(r.id, |ui| ui.menu_level(root_id, level, depth + 1, at, Some(left_end), text, None, f)))
    }

    // --- The menu bar -------------------------------------------------------------------

    /// A menu bar across the available width: `f` places its menus (`menu`). Alt pressed and
    /// let go alone, or F10, reaches it from the keyboard (Left and Right move between menus,
    /// Down or Enter opens one, Escape leaves it); Alt with a menu's first letter opens it.
    pub fn menu_bar<R>(&mut self, f: impl FnOnce(&mut Ui) -> R) -> R {
        let theme = self.theme().clone();
        let id = self.make_id("menu_bar");
        let mut st = self.ctx.state::<BarState>(id).clone();
        let open = rt(self.ctx).open;
        let in_bar = |ctx: &Context, st: &BarState| st.titles.iter().any(|(t, m, _)| ctx.memory.focus == Some(*t) || open == Some(*m));
        // Alt alone, or F10, goes to the bar or leaves it
        let m = self.ctx.input.modifiers;
        // (Neither behind an open modal dialog, nor in a disabled bar: `shortcut`, `take_event` and
        // `consume_key` give it nothing)
        let mut toggle = self.shortcut(Modifiers::NONE, Key::F10);
        // Alt tapped alone (the input adapters tell it, as the press and release can both come
        // between two frames)
        if self.take_event(|e| *e == InputEvent::AltTapped).is_some() {
            toggle = true;
        }
        if m.alt {
            // Alt and a menu's first letter opens it, unless the press typed a character (AltGr,
            // which Windows reports as Ctrl+Alt, and macOS's Option type them: €, @)
            let typed = m.ctrl || self.events().iter().any(|e| matches!(e, InputEvent::Text(_)));
            for (t, menu, first) in if typed { Vec::new() } else { st.titles.clone() } {
                if let Some(k) = first.and_then(Key::from_char)
                    && self.consume_key(k)
                {
                    let back = if in_bar(self.ctx, &st) {
                        st.return_focus
                    } else {
                        let (back, lender) = focus_for_bar(self.ctx);
                        lend_to_bar(self.ctx, id, lender);
                        back
                    };
                    st.return_focus = back;
                    let at = self.ctx.state::<BarTitle>(t).at;
                    self.ctx.open_menu(menu, at, true, back, Some(t));
                    break;
                }
            }
        }
        if toggle {
            if in_bar(self.ctx, &st) {
                rt(self.ctx).open = None;
                self.ctx.memory.set_focus(st.return_focus);
            } else if let Some(&(first, _, _)) = st.titles.first() {
                let (back, lender) = focus_for_bar(self.ctx);
                st.return_focus = back;
                lend_to_bar(self.ctx, id, lender);
                self.ctx.request_focus_visible(first);
            }
        }
        // On a title, with no menu open: the keys are the bar's, taken in the order made below,
        // once its titles are placed (so a title doesn't take Enter or Space as it's placed,
        // ahead of an Escape or an arrow pressed before them)
        let on_title = st.titles.iter().any(|(t, _, _)| self.ctx.memory.focus == Some(*t));
        let menu_open = st.titles.iter().any(|(_, m, _)| rt(self.ctx).open == Some(*m));
        let mut bar_keys = None;
        if on_title && !menu_open {
            // (A screen reader's requests stay for the titles they're for)
            let (requests, keys) = self.take_events().into_iter().partition(|e| matches!(e, InputEvent::Access(_)));
            self.give_back_events(requests);
            bar_keys = Some(keys);
        }
        let start = self.cursor();
        let w = self.available_width();
        // Titles that don't fit on one row go on to another (they ran on past the bar's end, out of sight): the bar
        // grows to hold them, drawn behind them once they're placed
        let first_row = Rect::from_min_size(start, vec2(w, theme.row_height + 4.0));
        let bg = self.ctx.painter.placeholder(self.layer, self.clip);
        self.access_node(id, first_row, Role::MenuBar, "");
        let saved = rt(self.ctx).bar.replace(BarFrame { id, ..Default::default() });
        // Its menus keep where focus goes back to in the bar's state as they're drawn (a click
        // on a title): theirs is the one kept, not the one from before them (2026-12-03: Escape
        // on a title, and F10, sent focus where it was before the click)
        self.ctx.state::<BarState>(id).return_focus = st.return_focus;
        let (r, used) = {
            let mut child = self.child_ui(first_row.expand(-2.0), Direction::Horizontal { wrap: true });
            child.access_parent = id;
            let r = f(&mut child);
            (r, child.used_rect())
        };
        let bar_rect = Rect::from_min_max(start, vec2(start.x + w, (used.max.y + 2.0).max(first_row.max.y)));
        self.ctx.painter.fill_placeholder(self.layer, bg, bar_rect, theme.header_bg, 0.0);
        self.set_access_rect(id, bar_rect);
        st.return_focus = self.ctx.state::<BarState>(id).return_focus;
        self.allocate(bar_rect.size());
        let bf = std::mem::replace(&mut rt(self.ctx).bar, saved).unwrap_or_default();
        // A menu's Left or Right at its top level: the menu beside it, opened as the keyboard
        // opens one
        let open_i = bf.titles.iter().position(|(_, m, _)| rt(self.ctx).open == Some(*m));
        let focus_i = bf.titles.iter().position(|(t, _, _)| self.ctx.memory.focus == Some(*t));
        let n = bf.titles.len();
        if let (Some(i), true) = (open_i, bf.moved != 0 && n > 0) {
            let j = (i as i32 + bf.moved).rem_euclid(n as i32) as usize;
            let (t, menu, _) = bf.titles[j];
            let at = self.ctx.state::<BarTitle>(t).at;
            let back = root(self.ctx, bf.titles[i].1).return_focus;
            self.ctx.open_menu(menu, at, true, back, Some(t));
        } else if let (Some(mut i), None) = (focus_i, open_i) {
            // On a title, with no menu open: each press in the order made, moving on from the
            // last. Once one opens the title's menu, the rest are held for it (it's drawn next
            // frame); once one leaves the bar, the rest are left for the app.
            let m = self.ctx.input.modifiers;
            let plain = !(m.command || m.ctrl || m.alt);
            let (mut rest, mut hold) = (Vec::new(), Vec::new());
            let (mut moved, mut opened, mut left) = (false, false, false);
            let mut drop = None;
            for e in bar_keys.take().unwrap_or_else(|| self.take_events()) {
                if let Some(k) = drop
                    && e == InputEvent::Key(k)
                {
                    drop = None;
                    continue;
                }
                if left {
                    rest.push(e);
                } else if opened {
                    if menu_key(&e, plain) {
                        keep_typed(e, &mut hold, &mut rest, &mut drop);
                    } else {
                        rest.push(e);
                    }
                } else {
                    match e {
                        InputEvent::Key(Key::Right) => (i, moved) = ((i + 1) % n, true),
                        InputEvent::Key(Key::Left) => (i, moved) = ((i + n - 1) % n, true),
                        // (Down or Up opens it, as Enter or Space do with no command, Ctrl or Alt)
                        InputEvent::Key(k @ (Key::Down | Key::Up | Key::Enter | Key::Space)) if plain || matches!(k, Key::Down | Key::Up) => {
                            let (t, menu, _) = bf.titles[i];
                            let at = self.ctx.state::<BarTitle>(t).at;
                            self.ctx.open_menu(menu, at, true, st.return_focus, Some(t));
                            opened = true;
                        }
                        InputEvent::Key(Key::Escape) => {
                            self.ctx.memory.set_focus(st.return_focus);
                            left = true;
                        }
                        _ => rest.push(e),
                    }
                }
            }
            self.give_back_events(rest);
            // (A menu opened here is drawn next frame)
            if opened {
                self.ctx.output.needs_repaint = true;
            }
            if moved && !opened && !left {
                self.ctx.request_focus_visible(bf.titles[i].0);
            }
            if !hold.is_empty() {
                let frame = self.ctx.memory.frame;
                let rt = rt(self.ctx);
                (rt.held, rt.held_at) = (hold, frame);
                self.ctx.output.needs_repaint = true;
            }
        }
        // Keys taken for a bar whose menu opened as it was drawn (a click on a title): the
        // menu's are held for it, as when a key opens it, and the rest are the app's
        if let Some(keys) = bar_keys {
            let m = self.ctx.input.modifiers;
            let plain = !(m.command || m.ctrl || m.alt);
            let (mut rest, mut hold, mut drop) = (Vec::new(), Vec::new(), None);
            for e in keys {
                if let Some(k) = drop
                    && e == InputEvent::Key(k)
                {
                    drop = None;
                    continue;
                }
                if open_i.is_some() && menu_key(&e, plain) {
                    keep_typed(e, &mut hold, &mut rest, &mut drop);
                } else {
                    rest.push(e);
                }
            }
            self.give_back_events(rest);
            if !hold.is_empty() {
                let frame = self.ctx.memory.frame;
                let rt = rt(self.ctx);
                (rt.held, rt.held_at) = (hold, frame);
                self.ctx.output.needs_repaint = true;
            }
        }
        st.titles = bf.titles;
        st.rect = bar_rect;
        *self.ctx.state::<BarState>(id) = st;
        r
    }

    /// A menu of the menu bar, titled `title`: `f` places its items while it's open (by a
    /// click on its title, or the keyboard). Pointing at another title while one is open opens
    /// that one. Returns what `f` returned, while open.
    pub fn menu<R>(&mut self, title: &str, f: impl FnOnce(&mut Ui) -> R) -> Option<R> {
        let theme = self.theme().clone();
        let Some(bar) = rt(self.ctx).bar.as_ref().map(|b| b.id) else {
            // (Outside a menu bar: a submenu, or nothing)
            return self.submenu(title, f);
        };
        let galley = self.layout_text(title, theme.text_size, None);
        // A title wider than what's left of the bar ends with "…" in it (it ran on past the bar's end), as narrow as
        // "…" at least; its whole text is its tooltip, and what a screen reader reads
        let pad = theme.button_padding.x;
        let natural = galley.size.x + pad * 2.0;
        let room = match self.layout.dir {
            Direction::Horizontal { wrap: false } => self.available_width(),
            _ => self.layout.max_rect.width(),
        };
        let least = self.layout_text("\u{2026}", theme.text_size, None).size.x + pad * 2.0;
        let w = if room.is_finite() && natural > room + 0.5 { room.max(least).min(natural) } else { natural };
        let cut = w < natural - 0.5;
        let galley = if cut { self.layout_text_fitted(title, theme.text_size, w - pad * 2.0).0 } else { galley };
        let rect = self.allocate(vec2(w, theme.row_height));
        let id = self.make_id(("menu", title));
        let menu_id = id.with("menu");
        let bar_rect = self.ctx.state::<BarState>(bar).rect;
        self.ctx.close_menu_on_press_outside(menu_id, bar_rect);
        // (A frame holds one key at most, `Context::begin_frame`, so Space there before and
        // gone after is Space taken by the title)
        let space_before = self.key_pressed(Key::Space);
        let r = self.interact(rect, id, Sense::CLICK_NO_TAB);
        // (Clicked by the Space key: the title has focus, a screen reader having put it there)
        let spaced = r.clicked && space_before && !self.key_pressed(Key::Space);
        let at = vec2(rect.min.x, rect.max.y + 2.0);
        self.ctx.state::<BarTitle>(id).at = at;
        let open_now = rt(self.ctx).open;
        let other_open = open_now.is_some_and(|o| o != menu_id && self.ctx.state::<BarState>(bar).titles.iter().any(|(_, m, _)| *m == o));
        let bar_focus = self.ctx.state::<BarState>(bar).return_focus;
        let moved = self.ctx.prev_pointer != self.ctx.input.pointer;
        // Focus goes back to where it was when the bar came into use: on a title or in one of
        // its menus, where it was before; otherwise where it is now (a title takes no focus,
        // and a press on it kept none, so by the release focus was on nothing; 2026-12-03)
        let titles = self.ctx.state::<BarState>(bar).titles.clone();
        // (Focus in another open menu, a field's context menu, is where that one gives it back)
        let (focus, lender) = focus_for_bar(self.ctx);
        let in_bar = focus == Some(id) || open_now.is_some_and(|o| o == menu_id) || titles.iter().any(|(t, m, _)| focus == Some(*t) || open_now == Some(*m));
        // (A press on a title keeps focus where it is, on the bar too: F10, then a click on a
        // title let the press clear it, and focus went back to nothing, 2026-12-03)
        if r.pressed {
            self.ctx.memory.focus_claimed = true;
            if !in_bar {
                self.ctx.state::<BarState>(bar).return_focus = focus;
            }
        }
        if r.clicked {
            if open_now == Some(menu_id) {
                self.ctx.close_menu(menu_id, false);
                // (The space Space typed goes with it, not to the field focus went back to; its
                // menu isn't drawn to take it, 2026-12-03)
                if spaced {
                    self.take_event(space_typed);
                }
            } else {
                let keyed = !self.ctx.input.primary.released;
                let back = if in_bar { bar_focus } else { focus };
                if !in_bar {
                    lend_to_bar(self.ctx, bar, lender);
                }
                self.ctx.state::<BarState>(bar).return_focus = back;
                self.ctx.open_menu(menu_id, at, keyed, back, Some(id));
            }
        } else if r.hovered && moved && other_open {
            let back = open_now.map(|o| root(self.ctx, o).return_focus).unwrap_or(bar_focus);
            self.ctx.open_menu(menu_id, at, false, back, Some(id));
        }
        let open = rt(self.ctx).open == Some(menu_id);
        let lit = open || r.hovered || r.has_focus;
        if lit {
            self.paint_rect(rect, if open { theme.button_on.idle.bg } else { theme.button.hovered.bg }, theme.radius);
        }
        let color = if open { theme.button_on.idle.text } else { theme.text };
        self.paint_galley(rect.center() - galley.size * 0.5, &galley, color);
        self.access(&r, Role::MenuItem, title).expanded = Some(open);
        if cut {
            self.tooltip(&r, title);
        }
        if let Some(b) = rt(self.ctx).bar.as_mut() {
            b.titles.push((id, menu_id, title.chars().next().and_then(|c| c.to_lowercase().next())));
        }
        if !open {
            return None;
        }
        Some(self.with_access_parent(id, |ui| ui.menu_level(menu_id, menu_id, 0, at, None, title, Some(bar), f)))
    }
}

/// Where a menu bar's title opens its menu.
#[derive(Default)]
struct BarTitle {
    at: Vec2,
}

#[cfg(test)]
mod tests {
    use crate::access::{AccessAction, Role};
    use crate::harness::Harness;
    use crate::input::{InputEvent, Key, Modifiers};
    use crate::ui::Ui;
    use crate::vec2;
    use super::aims_at;
    use crate::geom::Rect;

    #[derive(Default)]
    struct Doc {
        log: Vec<&'static str>,
        wrap: bool,
    }

    fn items(ui: &mut Ui, s: &mut Doc) {
        if ui.menu_item_shortcut("Cut", "Ctrl+X").clicked() {
            s.log.push("cut");
        }
        if ui.menu_item_shortcut("Copy", "Ctrl+C").clicked() {
            s.log.push("copy");
        }
        ui.add_enabled(false, |ui| ui.menu_item("Paste"));
        ui.menu_separator();
        ui.menu_check(&mut s.wrap, "Word wrap");
        ui.submenu("Share", |ui| {
            if ui.menu_item("Email").clicked() {
                s.log.push("email");
            }
            if ui.menu_item("Link").clicked() {
                s.log.push("link");
            }
        });
        if ui.menu_item("Delete").clicked() {
            s.log.push("delete");
        }
    }

    fn app(ui: &mut Ui, s: &mut Doc) {
        let r = ui.button("Document");
        ui.context_menu(&r, |ui| items(ui, s));
        ui.button("Elsewhere");
    }

    fn focused<S: 'static>(h: &Harness<S>) -> String {
        h.focused().map(|n| n.label).unwrap_or_default()
    }

    /// The pointer rests where it is long enough for a submenu under it to open.
    fn rest<S: 'static>(h: &mut Harness<S>) {
        let d = h.ctx().theme.submenu_delay;
        h.pass_time(d);
        h.step();
    }

    #[test]
    fn a_right_click_opens_the_menu_and_choosing_an_item_acts_and_closes_it() {
        let mut h = Harness::new_state(app, Doc::default());
        assert!(h.query(Role::Menu, "").is_none());
        h.right_click(Role::Button, "Document");
        let menu = h.get(Role::Menu, "");
        let items: Vec<String> = h.tree().descendants(menu.id).iter().filter(|n| matches!(n.role, Role::MenuItem | Role::MenuItemCheckBox)).map(|n| n.label.clone()).collect();
        assert_eq!(items, ["Cut", "Copy", "Paste", "Word wrap", "Share", "Delete"]);
        assert_eq!(h.get(Role::MenuItem, "Copy").shortcut.as_deref(), Some("Ctrl+C"));
        assert_eq!(h.get(Role::MenuItem, "Copy").position, Some((2, 6)));
        assert!(h.get(Role::MenuItem, "Paste").disabled);
        assert_eq!(h.get(Role::MenuItem, "Share").expanded, Some(false));
        h.click(Role::MenuItem, "Copy");
        assert_eq!(h.state().log, ["copy"]);
        assert!(h.query(Role::Menu, "").is_none(), "closed");
        // A check item flips
        h.right_click(Role::Button, "Document");
        h.click(Role::MenuItemCheckBox, "Word wrap");
        assert!(h.state().wrap);
        h.right_click(Role::Button, "Document");
        assert_eq!(h.get(Role::MenuItemCheckBox, "Word wrap").toggled, Some(true.into()));
    }

    /// A button's menu opens under it on a click, closes on another, gives the app the item
    /// chosen, and opens from the keyboard with its first item highlighted.
    #[test]
    fn a_buttons_menu_opens_under_it_and_a_second_click_closes_it() {
        let mut h = Harness::new_state(|ui: &mut Ui, chosen: &mut Vec<&str>| {
            let r = ui.button("Logins");
            ui.button_menu(&r, |ui| {
                for item in ["First", "Second"] {
                    if ui.menu_item(item).clicked() {
                        chosen.push(item);
                    }
                }
            });
        }, Vec::new());
        assert!(h.query(Role::MenuItem, "First").is_none());
        h.click(Role::Button, "Logins").step();
        let (button, item) = (h.get(Role::Button, "Logins"), h.get(Role::MenuItem, "First"));
        assert!(item.rect.min.y >= button.rect.max.y, "under it");
        assert_eq!(button.expanded, Some(true));
        h.click(Role::Button, "Logins").step();
        assert!(h.query(Role::MenuItem, "First").is_none(), "closed by a second click");
        assert_eq!(h.get(Role::Button, "Logins").expanded, Some(false));
        h.click(Role::Button, "Logins").step();
        h.click(Role::MenuItem, "Second").step();
        assert_eq!(*h.state(), ["Second"]);
        assert!(h.query(Role::MenuItem, "Second").is_none(), "closed by the choice");
        h.focus(Role::Button, "Logins").press(Key::Enter);
        h.steps(2);
        h.press(Key::Enter);
        h.steps(2);
        assert_eq!(*h.state(), ["Second", "First"]);
    }

    #[test]
    fn an_item_removed_while_focused_hands_its_keys_to_no_other() {
        // Copy goes while it's focused; Delete takes its place
        let mut h = Harness::new_state(
            |ui, s: &mut (bool, Vec<&'static str>)| {
                let r = ui.button("Document");
                ui.context_menu(&r, |ui| {
                    for (name, shown) in [("Cut", true), ("Copy", !s.0), ("Delete", true), ("Delete", true)] {
                        if shown && ui.menu_item(name).clicked() {
                            s.1.push(name);
                        }
                    }
                });
            },
            (false, Vec::new()),
        );
        h.press(Key::Tab).shortcut(Modifiers::SHIFT, Key::F10).press(Key::Down);
        assert_eq!(focused(&h), "Copy");
        h.state_mut().0 = true;
        h.press(Key::Enter);
        assert!(h.state().1.is_empty(), "Enter chose nothing: {:?}", h.state().1);
        // Items with the same text each have their own id
        let ids: Vec<_> = h.all(Role::MenuItem).iter().filter(|n| n.label == "Delete").map(|n| n.id).collect();
        assert_eq!(ids.len(), 2);
        assert_ne!(ids[0], ids[1]);
    }

    #[test]
    fn a_press_outside_closes_it_and_a_disabled_item_does_nothing() {
        let mut h = Harness::new_state(app, Doc::default());
        h.right_click(Role::Button, "Document");
        let paste = h.get(Role::MenuItem, "Paste").rect.center();
        h.click_at(paste);
        assert!(h.state().log.is_empty());
        h.get(Role::Menu, "");
        h.click_at(vec2(700.0, 500.0));
        assert!(h.query(Role::Menu, "").is_none());
    }

    #[test]
    fn the_keyboard_opens_moves_through_and_closes_it_and_focus_comes_back() {
        let mut h = Harness::new_state(app, Doc::default());
        h.press(Key::Tab);
        assert_eq!(focused(&h), "Document");
        h.shortcut(Modifiers::SHIFT, Key::F10);
        assert_eq!(focused(&h), "Cut", "the first item");
        h.press(Key::Down).press(Key::Down);
        assert_eq!(focused(&h), "Word wrap", "past the disabled item and the line");
        h.press(Key::End);
        assert_eq!(focused(&h), "Delete");
        h.press(Key::Down);
        assert_eq!(focused(&h), "Cut", "round to the top");
        h.press(Key::Up);
        assert_eq!(focused(&h), "Delete");
        h.press(Key::Home);
        assert_eq!(focused(&h), "Cut");
        // A letter jumps to the next item starting with it
        h.type_text("c");
        assert_eq!(focused(&h), "Copy");
        h.type_text("d");
        assert_eq!(focused(&h), "Delete");
        h.press(Key::Escape);
        assert!(h.query(Role::Menu, "").is_none());
        assert_eq!(focused(&h), "Document", "focus is back");
        // The menu key opens it too, and Enter chooses
        h.press(Key::ContextMenu);
        h.press(Key::Down).press(Key::Enter);
        assert_eq!(h.state().log, ["copy"]);
        assert_eq!(focused(&h), "Document");
    }

    #[test]
    fn submenus_open_and_close_with_the_pointer_and_the_keyboard() {
        let mut h = Harness::new_state(app, Doc::default());
        h.right_click(Role::Button, "Document");
        h.hover(Role::MenuItem, "Share");
        assert_eq!(h.get(Role::MenuItem, "Share").expanded, Some(false), "not until the pointer rests on it");
        rest(&mut h);
        assert_eq!(h.get(Role::MenuItem, "Share").expanded, Some(true));
        h.get(Role::Menu, "Share");
        h.click(Role::MenuItem, "Link");
        assert_eq!(h.state().log, ["link"]);
        assert!(h.query(Role::Menu, "").is_none(), "the whole menu closes");
        // From the keyboard: Right opens it at its first item, Left goes back
        h.focus(Role::Button, "Document");
        h.shortcut(Modifiers::SHIFT, Key::F10);
        h.type_text("s");
        assert_eq!(focused(&h), "Share");
        h.press(Key::Right);
        assert_eq!(focused(&h), "Email");
        h.press(Key::Down);
        assert_eq!(focused(&h), "Link");
        h.press(Key::Left);
        assert_eq!(focused(&h), "Share");
        assert!(h.query(Role::Menu, "Share").is_none());
        // Enter opens it too, and Escape closes one level at a time
        h.press(Key::Enter);
        assert_eq!(focused(&h), "Email");
        h.press(Key::Escape);
        assert_eq!(focused(&h), "Share");
        h.get(Role::Menu, "");
        h.press(Key::Escape);
        assert!(h.query(Role::Menu, "").is_none());
        assert_eq!(focused(&h), "Document");
    }

    #[test]
    fn the_pointer_aims_at_a_submenu_inside_the_triangle_toward_its_near_side() {
        let sub = Rect::from_min_max(vec2(100.0, 0.0), vec2(200.0, 100.0));
        assert!(aims_at(vec2(50.0, 20.0), vec2(80.0, 60.0), sub), "down and across, toward it");
        assert!(!aims_at(vec2(50.0, 20.0), vec2(50.0, 44.0), sub), "straight down");
        assert!(!aims_at(vec2(50.0, 20.0), vec2(30.0, 30.0), sub), "away from it");
        assert!(!aims_at(vec2(50.0, 20.0), vec2(50.0, 20.0), sub), "not moving");
        // On the left of its menu: toward its right side
        let left = Rect::from_min_max(vec2(0.0, 0.0), vec2(40.0, 100.0));
        assert!(aims_at(vec2(90.0, 20.0), vec2(60.0, 50.0), left));
        assert!(!aims_at(vec2(90.0, 20.0), vec2(60.0, 50.0), Rect::NOTHING), "no submenu");
    }

    /// Heading from a submenu's item toward the submenu across the item below leaves it open;
    /// resting on that item, or moving straight onto it, highlights it and closes the submenu.
    #[test]
    fn items_crossed_on_the_way_to_a_submenu_leave_it_open() {
        let mut h = Harness::new_state(app, Doc::default());
        h.right_click(Role::Button, "Document");
        h.hover(Role::MenuItem, "Share");
        rest(&mut h);
        assert_eq!(h.get(Role::MenuItem, "Share").expanded, Some(true));
        let delete = h.get(Role::MenuItem, "Delete").rect;
        let toward = vec2(delete.max.x - 3.0, delete.center().y);
        h.hover_at(toward);
        assert_eq!(h.get(Role::MenuItem, "Share").expanded, Some(true), "still open on the way");
        assert_eq!(focused(&h), "Share");
        rest(&mut h);
        assert_eq!(focused(&h), "Delete", "rested on, it's highlighted");
        // (Its submenu was drawn before the item rested on: closed from the frame asked for next)
        assert!(h.output().needs_repaint);
        h.step();
        assert_eq!(h.get(Role::MenuItem, "Share").expanded, Some(false));
        // Straight down from the item: closed at once
        h.hover(Role::MenuItem, "Share");
        rest(&mut h);
        let share = h.get(Role::MenuItem, "Share").rect;
        h.hover_at(vec2(share.min.x + 10.0, share.center().y));
        h.hover_at(vec2(share.min.x + 10.0, delete.center().y));
        h.step();
        assert_eq!(h.get(Role::MenuItem, "Share").expanded, Some(false));
        assert_eq!(focused(&h), "Delete");
    }

    #[test]
    fn a_submenu_collapsed_by_a_screen_reader_gives_the_keys_back_to_its_menu() {
        let mut h = Harness::new_state(app, Doc::default());
        h.focus(Role::Button, "Document");
        h.shortcut(Modifiers::SHIFT, Key::F10);
        h.type_text("s");
        h.press(Key::Right);
        assert_eq!(focused(&h), "Email");
        h.request(Role::MenuItem, "Share", AccessAction::Collapse);
        h.step();
        assert!(h.query(Role::Menu, "Share").is_none());
        assert_eq!(focused(&h), "Share", "focus is back on the item that opened it");
        h.press(Key::Down);
        assert_ne!(focused(&h), "Share", "the menu takes the arrows again");
        h.press(Key::Escape);
        assert!(h.query(Role::Menu, "").is_none(), "and Escape closes it");
        assert_eq!(focused(&h), "Document");
    }

    #[test]
    fn a_screen_reader_opens_the_context_menu() {
        let mut h = Harness::new_state(app, Doc::default());
        assert!(h.get(Role::Button, "Document").context_menu, "it says it has one");
        h.request(Role::Button, "Document", AccessAction::ShowContextMenu);
        h.get(Role::Menu, "");
        assert_eq!(focused(&h), "Cut");
    }

    fn bar_app(ui: &mut Ui, s: &mut Doc) {
        ui.menu_bar(|ui| {
            ui.menu("File", |ui| {
                if ui.menu_item("New").clicked() {
                    s.log.push("new");
                }
                if ui.menu_item("Open").clicked() {
                    s.log.push("open");
                }
            });
            ui.menu("Edit", |ui| items(ui, s));
            ui.menu("View", |ui| {
                ui.menu_check(&mut s.wrap, "Word wrap");
            });
        });
        ui.button("Body");
    }

    #[test]
    fn the_menu_bar_opens_its_menus_by_click_and_by_pointing() {
        let mut h = Harness::new_state(bar_app, Doc::default());
        h.get(Role::MenuBar, "");
        h.click(Role::MenuItem, "File");
        assert_eq!(h.get(Role::MenuItem, "File").expanded, Some(true));
        h.hover(Role::MenuItem, "Edit");
        // (The title before it was drawn open before the pointer reached Edit's)
        h.step();
        assert_eq!(h.get(Role::MenuItem, "File").expanded, Some(false));
        h.get(Role::Menu, "Edit");
        h.click(Role::MenuItem, "Cut");
        assert_eq!(h.state().log, ["cut"]);
        assert!(h.query(Role::Menu, "Edit").is_none());
        // A second click on the title closes its menu
        h.click(Role::MenuItem, "View");
        h.click(Role::MenuItem, "View");
        assert!(h.query(Role::Menu, "View").is_none());
    }

    /// Titles that don't fit along a narrow bar go on to another row of it, the bar growing to hold them and what's
    /// after it placed below (they ran on past the bar's end, out of sight); a title wider than the whole bar ends with
    /// "…" in it, its whole text its tooltip and what a screen reader reads.
    #[test]
    fn a_narrow_menu_bar_wraps_its_titles_and_ends_one_too_wide_with_an_ellipsis() {
        const LONG: &str = "Tools for this project's pages, scripts and parts";
        let mut h = Harness::new(|ui| {
            ui.menu_bar(|ui| {
                for t in ["File", "Edit", "View", "Window", "Help", LONG] {
                    ui.menu(t, |ui| {
                        ui.menu_item("Item");
                    });
                }
            });
            ui.button("Body");
        });
        h.set_size(vec2(200.0, 400.0)).step();
        let bar = h.get(Role::MenuBar, "").rect;
        let titles = h.all(Role::MenuItem);
        assert_eq!(titles.len(), 6);
        for t in &titles {
            assert!(t.rect.max.x <= 200.5 && bar.contains(t.rect.min) && bar.contains(t.rect.max), "{} at {:?} outside the bar {bar:?}", t.label, t.rect);
        }
        assert!(titles.iter().any(|t| t.rect.min.y > titles[0].rect.max.y), "on more than one row: {titles:?}");
        assert!(h.get(Role::Button, "Body").rect.min.y >= bar.max.y, "what's after it below it");
        assert_eq!(h.get(Role::MenuItem, LONG).description.as_deref(), Some(LONG), "its whole text as its tooltip");
        assert_eq!(h.get(Role::MenuItem, "File").description, None, "one that fits is left whole");
        // Its menu opens under its own row
        h.click(Role::MenuItem, LONG);
        assert!(h.get(Role::Menu, LONG).rect.min.y >= h.get(Role::MenuItem, LONG).rect.max.y);
    }

    #[test]
    fn f10_and_alt_reach_the_menu_bar_and_the_arrows_move_along_it() {
        let mut h = Harness::new_state(bar_app, Doc::default());
        // (The bar's titles aren't in the Tab order: it's one stop, reached with Alt or F10)
        h.press(Key::Tab);
        assert_eq!(focused(&h), "Body");
        h.press(Key::F10);
        assert_eq!(focused(&h), "File");
        h.press(Key::Right);
        assert_eq!(focused(&h), "Edit");
        h.press(Key::Down);
        assert_eq!(focused(&h), "Cut", "the menu opens at its first item");
        h.press(Key::Right);
        assert_eq!(focused(&h), "Word wrap", "the next menu, opened");
        h.press(Key::Left).press(Key::Left);
        assert_eq!(focused(&h), "New", "back past Edit to File");
        h.press(Key::Escape);
        assert!(h.query(Role::Menu, "File").is_none());
        assert_eq!(focused(&h), "File", "Escape leaves the title focused");
        h.press(Key::Escape);
        assert_eq!(focused(&h), "Body", "and leaves the bar");
        // Alt pressed and let go alone reaches it; Alt with a letter opens that menu
        h.events(vec![InputEvent::AltTapped], Modifiers::NONE);
        assert_eq!(focused(&h), "File");
        h.press(Key::F10);
        assert_eq!(focused(&h), "Body");
        h.shortcut(Modifiers::ALT, Key::V);
        h.hold(Modifiers::NONE).step();
        assert_eq!(focused(&h), "Word wrap");
        h.press(Key::Enter);
        assert!(h.state().wrap);
        assert_eq!(focused(&h), "Body", "focus goes back once an item is chosen");
        // A character typed with AltGr (Ctrl+Alt on Windows) or Option opens no menu
        h.events(vec![InputEvent::Key(Key::E), InputEvent::Text("€".into())], Modifiers { alt: true, ctrl: true, ..Modifiers::NONE });
        h.events(vec![InputEvent::Key(Key::E), InputEvent::Text("é".into())], Modifiers::ALT);
        assert!(h.query(Role::Menu, "Edit").is_none());
        assert_eq!(focused(&h), "Body");
    }

    #[test]
    fn a_submenu_removed_while_open_gives_the_keys_back_to_its_menu() {
        let mut h = Harness::new_state(
            |ui, s: &mut (bool, Doc)| {
                let r = ui.button("Document");
                let (share, doc) = (s.0, &mut s.1);
                ui.context_menu(&r, |ui| {
                    if ui.menu_item("Cut").clicked() {
                        doc.log.push("cut");
                    }
                    if share {
                        ui.submenu("Share", |ui| {
                            ui.menu_item("Email");
                        });
                    }
                    if ui.menu_item("Delete").clicked() {
                        doc.log.push("delete");
                    }
                });
            },
            (true, Doc::default()),
        );
        h.focus(Role::Button, "Document");
        h.shortcut(Modifiers::SHIFT, Key::F10);
        h.type_text("s");
        h.press(Key::Right);
        assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("Email"));
        h.state_mut().0 = false;
        h.step();
        assert!(h.query(Role::Menu, "Share").is_none());
        h.press(Key::Down);
        let at = h.focused().map(|n| n.label).unwrap_or_default();
        assert!(at == "Cut" || at == "Delete", "the menu takes the arrows: {at}");
        h.press(Key::Escape);
        assert!(h.query(Role::Menu, "").is_none(), "and Escape closes it");
        assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("Document"));
    }

    #[test]
    fn a_context_menu_whose_widget_is_no_longer_drawn_closes() {
        let mut h = Harness::new_state(
            |ui, s: &mut (Doc, bool)| {
                if s.1 {
                    let r = ui.button("Document");
                    ui.context_menu(&r, |ui| items(ui, &mut s.0));
                }
                ui.button("Elsewhere");
            },
            (Doc::default(), true),
        );
        h.right_click(Role::Button, "Document");
        assert!(h.query(Role::Menu, "").is_some());
        h.state_mut().1 = false;
        h.step();
        h.state_mut().1 = true;
        h.step();
        assert!(h.query(Role::Menu, "").is_none(), "it doesn't pop up again where it was");
        h.right_click(Role::Button, "Document");
        assert!(h.query(Role::Menu, "").is_some(), "and opens again as ever");
    }

    /// Two fields under a menu bar, the first with its own context menu (drawn while `.2`), in a
    /// dialog while `.3`.
    type Fields = (String, String, bool, bool);
    fn fields_app(ui: &mut Ui, s: &mut Fields) {
        let (a, b, menu, in_dialog) = s;
        let mut draw = |ui: &mut Ui| {
            ui.menu_bar(|ui| {
                ui.menu("File", |ui| {
                    ui.menu_item("New");
                });
            });
            let r = ui.text_edit(a, "Name");
            if *menu {
                ui.context_menu(&r, |ui| {
                    ui.menu_item("Something");
                });
            }
            ui.text_edit(b, "Other");
        };
        if *in_dialog {
            let mut open = true;
            ui.dialog(&mut open, "Fields", draw);
        } else {
            draw(ui);
        }
    }
    fn fields(in_dialog: bool) -> Harness<'static, Fields> {
        let mut h = Harness::new_state(fields_app, ("aaa".to_string(), "bbb".to_string(), true, in_dialog));
        h.steps(3);
        h
    }
    /// A way of doing something to `fields`.
    type Way = fn(&mut Harness<'static, Fields>);
    fn focused_label<S>(h: &Harness<S>) -> Option<String> {
        h.focused().map(|n| n.label)
    }

    /// A menu bar's menu opened with the mouse gives focus back to the field that had it
    /// (2026-12-03): the title takes no focus, so the press cleared it, and by the release
    /// focus was on nothing (a click whose press and release came in one frame kept it). Nor to
    /// a field that had it when the keyboard last came to the bar.
    #[test]
    fn a_menu_bar_menu_opened_by_a_click_gives_focus_back_to_where_it_was() {
        use crate::input::{ButtonState, UiInput};
        for one_frame in [false, true] {
            let mut h = fields(false);
            h.click(Role::TextInput, "Name");
            let p = h.get(Role::MenuItem, "File").rect.center();
            if one_frame {
                h.run(UiInput { pointer: Some(p), primary: ButtonState { down: false, pressed: true, released: true }, ..Default::default() });
            } else {
                h.click_at(p);
            }
            h.click(Role::MenuItem, "New");
            assert_eq!(focused_label(&h).as_deref(), Some("Name"), "one frame {one_frame}");
        }
        // The keyboard came to the bar from Name, then the mouse from Other
        let mut h = fields(false);
        h.click(Role::TextInput, "Name");
        h.press(Key::F10);
        h.press(Key::Escape);
        assert_eq!(focused_label(&h).as_deref(), Some("Name"));
        h.click(Role::TextInput, "Other");
        h.press(Key::End);
        h.click(Role::MenuItem, "File");
        h.click(Role::MenuItem, "New");
        assert_eq!(focused_label(&h).as_deref(), Some("Other"));
        h.type_text("Z");
        assert_eq!((h.state().0.as_str(), h.state().1.as_str()), ("aaa", "bbbZ"));
    }

    /// A screen reader opening a menu bar's menu: focus goes back to where it is, not to where it
    /// was when the keyboard last came to the bar (2026-12-03).
    #[test]
    fn a_menu_bar_menu_opened_by_a_screen_reader_gives_focus_back_to_where_it_was() {
        for stale in [false, true] {
            let mut h = fields(false);
            if stale {
                h.click(Role::TextInput, "Name");
                h.press(Key::F10);
                h.press(Key::Escape);
            }
            h.click(Role::TextInput, "Other");
            h.press(Key::End);
            h.request(Role::MenuItem, "File", AccessAction::Click);
            h.steps(2);
            // New chosen
            h.press(Key::Enter);
            assert_eq!(focused_label(&h).as_deref(), Some("Other"), "stale {stale}");
        }
    }

    /// Escape on a menu bar's title, after Escape closed the menu a click opened, gives focus back
    /// to where it was before the click, and so do F10 and Alt there: the bar kept the place
    /// it had before its menus were drawn, overwriting the one the click put (2026-12-03).
    #[test]
    fn escape_on_a_title_after_a_clicked_menu_closes_gives_focus_back_to_where_it_was() {
        for stale in [false, true] {
            let mut h = fields(false);
            if stale {
                h.click(Role::TextInput, "Name");
                h.press(Key::F10);
                h.press(Key::Escape);
            }
            h.click(Role::TextInput, "Other");
            h.press(Key::End);
            h.click(Role::MenuItem, "File");
            h.steps(2);
            h.press(Key::Escape);
            h.steps(1);
            assert_eq!(focused_label(&h).as_deref(), Some("File"), "stale {stale}");
            h.press(Key::Escape);
            h.steps(1);
            assert_eq!(focused_label(&h).as_deref(), Some("Other"), "stale {stale}");
            // (Typing goes to Other, not to Name; its focus was lent to the bar, so the caret
            // End left is kept)
            h.type_text("Z");
            assert_eq!((h.state().0.as_str(), h.state().1.as_str()), ("aaa", "bbbZ"), "stale {stale}");
        }
        let mut h = fields(false);
        h.click(Role::TextInput, "Other");
        h.click(Role::MenuItem, "File");
        h.steps(2);
        h.press(Key::Escape);
        h.steps(1);
        h.press(Key::F10);
        h.steps(1);
        assert_eq!(focused_label(&h).as_deref(), Some("Other"), "F10 leaves the bar");
    }

    /// Focus taken from a field to the menu bar (F10, Alt, a click on a title) is lent, as to
    /// the field's context menu: coming back (Escape on a title, F10 or Alt again, a menu's item
    /// chosen) keeps the field's selection, as desktop toolkits do (2026-12-03: it selected
    /// everything as focus arriving, and the next key replaced it all). Focus arriving
    /// by Tab, once the bar is left elsewhere, still selects everything.
    #[test]
    fn focus_lent_to_the_menu_bar_comes_back_to_a_field_with_its_selection() {
        let ways: [(&str, Way); 7] = [
            ("F10, Escape", |h| {
                h.press(Key::F10).press(Key::Escape);
            }),
            ("F10, F10", |h| {
                h.press(Key::F10).press(Key::F10);
            }),
            ("Alt, Alt", |h| {
                h.events(vec![InputEvent::AltTapped], Modifiers::NONE);
                h.events(vec![InputEvent::AltTapped], Modifiers::NONE);
            }),
            ("F10, Down, Escape, Escape", |h| {
                h.press(Key::F10).press(Key::Down).steps(1);
                h.press(Key::Escape).press(Key::Escape);
            }),
            ("click File, Escape, Escape", |h| {
                h.click(Role::MenuItem, "File").steps(2);
                h.press(Key::Escape).steps(1);
                h.press(Key::Escape);
            }),
            ("F10, Down, Enter", |h| {
                h.press(Key::F10).press(Key::Down).steps(1);
                h.press(Key::Enter);
            }),
            ("Alt+F, Escape, Escape", |h| {
                h.shortcut(Modifiers::ALT, Key::F);
                h.hold(Modifiers::NONE).steps(1);
                h.press(Key::Escape).press(Key::Escape);
            }),
        ];
        for (way, go) in ways {
            let mut h = fields(false);
            h.state_mut().0 = "hello world".to_string();
            h.click(Role::TextInput, "Name");
            h.press(Key::End);
            for _ in 0..5 {
                h.shortcut(Modifiers::SHIFT, Key::Left);
            }
            go(&mut h);
            h.steps(1);
            assert_eq!(focused_label(&h).as_deref(), Some("Name"), "{way}");
            h.type_text("Z");
            assert_eq!(h.state().0, "hello Z", "{way}: the selection was kept");
        }
        // Lent, then focus went elsewhere (a click on Other): coming to Name is arriving again
        for click in [false, true] {
            let mut h = fields(false);
            h.click(Role::TextInput, "Name");
            h.press(Key::End);
            h.press(Key::F10);
            h.click(Role::TextInput, "Other");
            if click {
                h.click(Role::TextInput, "Name");
            } else {
                h.shortcut(Modifiers::SHIFT, Key::Tab);
            }
            h.steps(1);
            assert_eq!(focused_label(&h).as_deref(), Some("Name"), "click {click}");
            h.type_text("Y");
            if click {
                assert_eq!(h.state().0, "aaaY", "a click places the caret");
            } else {
                assert_eq!(h.state().0, "Y", "arriving selects everything");
            }
        }
    }

    /// Space choosing a menu item takes the space it typed with it (2026-12-03): the rest of the
    /// frame went to the app, the space too, and the field focus went back to took it, replacing
    /// its selection. However the menu was opened, the item reached, and whichever of the key
    /// and its text came first.
    #[test]
    fn space_choosing_an_item_types_no_space_into_the_field_focus_goes_back_to() {
        fn space(h: &mut Harness<'static, Fields>) {
            h.events(vec![InputEvent::Key(Key::Space), InputEvent::Text(" ".into())], Modifiers::NONE);
        }
        let ways: [(&str, Way); 6] = [
            ("click", |h| {
                h.click(Role::MenuItem, "File").steps(2);
                h.press(Key::Down);
                space(h);
            }),
            ("F10", |h| {
                h.press(Key::F10).press(Key::Down).steps(1);
                space(h);
            }),
            ("screen reader", |h| {
                h.request(Role::MenuItem, "File", AccessAction::Click).steps(2);
                h.press(Key::Down);
                space(h);
            }),
            ("pointing", |h| {
                h.click(Role::MenuItem, "File").steps(2);
                h.hover(Role::MenuItem, "New");
                space(h);
            }),
            ("text first", |h| {
                h.press(Key::F10).press(Key::Down).steps(1);
                h.events(vec![InputEvent::Text(" ".into()), InputEvent::Key(Key::Space)], Modifiers::NONE);
            }),
            ("held from the title", |h| {
                h.press(Key::F10);
                h.events(vec![InputEvent::Key(Key::Down), InputEvent::Key(Key::Space), InputEvent::Text(" ".into())], Modifiers::NONE);
            }),
        ];
        for (way, go) in ways {
            let mut h = fields(false);
            h.click(Role::TextInput, "Name");
            go(&mut h);
            h.steps(2);
            assert!(h.query(Role::Menu, "File").is_none(), "{way}: New chosen");
            assert_eq!(focused_label(&h).as_deref(), Some("Name"), "{way}");
            assert_eq!(h.state().0, "aaa", "{way}: no space typed");
        }
    }

    /// F10, then a menu opened with a click on a title (pressed in one frame, let go in the
    /// next), then an item chosen: focus goes back to the field it came to the bar from
    /// (2026-12-03: with the keyboard on the bar the press on the title wasn't kept as taking
    /// focus, so the press cleared it, and focus went back to nothing), with its caret.
    #[test]
    fn a_menu_opened_by_a_click_after_f10_gives_focus_back_to_the_field() {
        for (title, item) in [("File", "New"), ("File", "")] {
            let mut h = fields(false);
            h.click(Role::TextInput, "Other");
            h.press(Key::End);
            h.press(Key::F10);
            h.click(Role::MenuItem, title).steps(2);
            if item.is_empty() {
                // (A click on its title again closes it)
                h.click(Role::MenuItem, title).steps(2);
                assert_eq!(focused_label(&h).as_deref(), Some("Other"), "closed by its title");
                continue;
            }
            h.click(Role::MenuItem, item).steps(2);
            assert_eq!(focused_label(&h).as_deref(), Some("Other"), "{item}");
            h.type_text("Z");
            assert_eq!(h.state().1, "bbbZ", "{item}: its caret kept");
        }
    }

    /// The menu bar reached from the keyboard while a field's context menu is open (2026-12-03):
    /// the bar took focus as where it was, the context menu's, and leaving the bar sent it back
    /// to that menu, closed by then, so to nothing. It goes back to the field, which keeps its
    /// selection, as when the context menu closes.
    #[test]
    fn the_menu_bar_reached_from_a_field_s_context_menu_gives_focus_back_to_the_field() {
        let ways: [(&str, Way); 6] = [
            ("F10, Escape", |h| {
                h.press(Key::F10).press(Key::Escape);
            }),
            ("F10, F10", |h| {
                h.press(Key::F10).press(Key::F10);
            }),
            ("Alt, Escape", |h| {
                h.events(vec![InputEvent::AltTapped], Modifiers::NONE).press(Key::Escape);
            }),
            ("Alt+F, Escape, Escape", |h| {
                h.shortcut(Modifiers::ALT, Key::F).press(Key::Escape).press(Key::Escape);
            }),
            ("Alt+F, Enter", |h| {
                h.shortcut(Modifiers::ALT, Key::F).press(Key::Enter);
            }),
            ("a click on File, Escape, Escape", |h| {
                h.click(Role::MenuItem, "File").press(Key::Escape).press(Key::Escape);
            }),
        ];
        for (name, way) in ways {
            let mut h = fields(false);
            h.click(Role::TextInput, "Name");
            h.press(Key::End);
            h.shortcut(Modifiers::SHIFT, Key::Left);
            h.right_click(Role::TextInput, "Name");
            assert_eq!(h.focused().map(|n| n.role), Some(Role::Menu), "{name}");
            way(&mut h);
            h.steps(3);
            assert!(h.query(Role::MenuItem, "New").is_none() && h.query(Role::MenuItem, "Something").is_none(), "{name}: closed");
            assert_eq!(focused_label(&h).as_deref(), Some("Name"), "{name}");
            h.type_text("Z");
            assert_eq!(h.state().0, "aaZ", "{name}: the selection kept");
        }
    }

    /// Space on a menu bar's title whose menu is open (focus put there by a screen reader)
    /// closes it, and doesn't type a space into the field focus goes back to (2026-12-03: the
    /// menu wasn't drawn to take the space Space typed).
    #[test]
    fn space_on_the_title_of_its_open_menu_types_no_space() {
        for (name, events) in [
            ("Space first", vec![InputEvent::Key(Key::Space), InputEvent::Text(" ".into())]),
            ("the space first", vec![InputEvent::Text(" ".into()), InputEvent::Key(Key::Space)]),
            ("Enter", vec![InputEvent::Key(Key::Enter)]),
        ] {
            let mut h = fields(false);
            h.click(Role::TextInput, "Name");
            h.press(Key::End);
            h.shortcut(Modifiers::SHIFT, Key::Left);
            h.press(Key::F10).press(Key::Down);
            h.request(Role::MenuItem, "File", AccessAction::Focus);
            h.steps(2);
            assert_eq!(focused(&h), "File", "{name}");
            assert!(h.query(Role::MenuItem, "New").is_some(), "{name}: open");
            h.events(events, Modifiers::NONE);
            h.steps(3);
            assert!(h.query(Role::MenuItem, "New").is_none(), "{name}: closed");
            assert_eq!(focused_label(&h).as_deref(), Some("Name"), "{name}");
            assert_eq!(h.state().0, "aaa", "{name}");
            h.type_text("Z");
            assert_eq!(h.state().0, "aaZ", "{name}: the selection kept");
        }
    }

    /// A toast's Dismiss reached from an open menu (a screen reader moving focus there), the menu
    /// closing as focus left it: dismissing the toast gives focus back to where the menu would
    /// have, not to its item gone with it (2026-12-03).
    #[test]
    fn dismissing_a_toast_reached_from_an_open_menu_gives_focus_back_to_where_the_menu_would() {
        use crate::widgets::Toast;
        type S = (String, String, bool);
        fn app(ui: &mut Ui, s: &mut S) {
            let (a, b, toast) = s;
            ui.menu_bar(|ui| {
                ui.menu("File", |ui| {
                    ui.menu_item("New");
                });
            });
            ui.text_edit(a, "A");
            let r = ui.button("Doc");
            ui.context_menu(&r, |ui| {
                ui.menu_item("m0");
            });
            ui.text_edit(b, "B");
            if std::mem::take(toast) {
                ui.ctx().toast(Toast::new("hi").duration(f64::INFINITY));
            }
            ui.show_toasts();
        }
        for (case, expect) in [("bar", "B"), ("bar title", "B"), ("screen reader", "Doc"), ("keys", "Doc"), ("none", "B")] {
            let mut h = Harness::new_state(app, (String::new(), String::new(), false));
            h.set_size(vec2(600.0, 400.0));
            h.steps(2);
            h.click(Role::TextInput, "B");
            h.state_mut().2 = true;
            h.steps(3);
            match case {
                "bar" => {
                    h.press(Key::F10).press(Key::Down);
                }
                // (Focus on a title, no menu open: the toast gave it back to the title, which
                // takes no focus, so to nothing)
                "bar title" => {
                    h.press(Key::F10);
                }
                "screen reader" => {
                    h.request(Role::Button, "Doc", AccessAction::ShowContextMenu);
                }
                "keys" => {
                    h.focus(Role::Button, "Doc");
                    h.shortcut(Modifiers::SHIFT, Key::F10);
                }
                _ => {}
            }
            h.steps(3);
            let open = h.query(Role::Menu, "").is_some() || h.query(Role::Menu, "File").is_some();
            assert_eq!(open, !matches!(case, "none" | "bar title"), "{case}");
            let st = h.get(Role::Status, "hi").id;
            let dismiss = h.tree().descendants(st).into_iter().find(|n| n.role == Role::Button).unwrap().id;
            h.events(vec![InputEvent::Access(crate::access::AccessRequest { target: dismiss, action: AccessAction::Focus })], Modifiers::NONE);
            h.steps(3);
            assert_eq!(focused(&h), "Dismiss", "{case}");
            h.press(Key::Enter);
            h.steps(3);
            assert!(h.ctx().toasts().is_empty(), "{case}");
            assert_eq!(focused_label(&h).as_deref(), Some(expect), "{case}");
        }
    }

    /// A field's context menu the app stops drawing, in a dialog too (2026-12-03): focus was
    /// left on the menu, then on nothing. It goes back to the field, keeping its selection.
    #[test]
    fn a_context_menu_the_app_stops_drawing_gives_focus_back() {
        for in_dialog in [false, true] {
            let mut h = fields(in_dialog);
            h.click(Role::TextInput, "Name");
            h.press(Key::End);
            h.shortcut(Modifiers::SHIFT, Key::Left);
            h.right_click(Role::TextInput, "Name");
            assert_eq!(h.focused().map(|n| n.role), Some(Role::Menu));
            h.state_mut().2 = false;
            h.steps(3);
            assert_eq!(focused_label(&h).as_deref(), Some("Name"), "in dialog {in_dialog}");
            h.type_text("Z");
            assert_eq!(h.state().0, "aaZ", "in dialog {in_dialog}");
        }
    }

    #[test]
    fn a_menu_takes_keys_only_while_focus_is_in_it() {
        let app = |ui: &mut Ui, s: &mut (Doc, String, bool)| {
            let r = ui.button("Document");
            ui.context_menu(&r, |ui| items(ui, &mut s.0));
            let name = ui.text_edit(&mut s.1, "Name");
            // (The app moving focus, after the menu is drawn)
            if std::mem::take(&mut s.2) {
                ui.ctx.request_focus(name.id);
            }
        };
        // A screen reader moving focus to the field: the keys are the field's, and the menu
        // closes, focus staying in the field
        let mut h = Harness::new_state(app, (Doc::default(), String::new(), false));
        h.right_click(Role::Button, "Document");
        assert!(h.query(Role::Menu, "").is_some());
        h.focus(Role::TextInput, "Name");
        h.type_text("cab");
        assert_eq!(h.state().1, "cab");
        assert!(h.query(Role::Menu, "").is_none(), "closed");
        assert_eq!(focused(&h), "Name");
        h.press(Key::Escape);
        assert_ne!(focused(&h), "Document", "Escape is the field's");
        // Focus moved and a key typed in one frame (between two frames drawn): the key is the
        // field's
        let mut h = Harness::new_state(app, (Doc::default(), String::new(), false));
        h.right_click(Role::Button, "Document");
        let target = h.get(Role::TextInput, "Name").id;
        let events = vec![InputEvent::Access(crate::access::AccessRequest { target, action: AccessAction::Focus }), InputEvent::Key(Key::C), InputEvent::Text("c".into())];
        // (A frame takes every key it's given, not one: the widget's own order)
        h.ctx().whole_input = true;
        h.events(events, Modifiers::NONE);
        assert_eq!(h.state().1, "c");
        assert!(h.query(Role::Menu, "").is_none(), "closed");
        // From the keyboard, with focus on an item: the app moving it closes the menu too
        let mut h = Harness::new_state(app, (Doc::default(), String::new(), false));
        h.press(Key::Tab).shortcut(Modifiers::SHIFT, Key::F10);
        assert_eq!(focused(&h), "Cut");
        h.state_mut().2 = true;
        h.steps(2);
        assert!(h.query(Role::Menu, "").is_none(), "closed");
        h.type_text("d");
        h.press(Key::Down);
        assert_eq!(h.state().1, "d");
        assert_eq!(focused(&h), "Name");
        assert!(h.state().0.log.is_empty());
        // (Focus within it keeps it open and its keys working)
        let mut h = Harness::new_state(app, (Doc::default(), String::new(), false));
        h.press(Key::Tab).shortcut(Modifiers::SHIFT, Key::F10);
        h.type_text("s");
        h.press(Key::Right);
        assert_eq!(focused(&h), "Email");
        h.press(Key::Left);
        assert_eq!(focused(&h), "Share");
        h.type_text("d");
        assert_eq!(focused(&h), "Delete");
        h.press(Key::Enter);
        assert_eq!(h.state().0.log, ["delete"]);
    }

    /// Enter (or Space) pressed as a menu opens, before it's drawn, waits for it: it chooses
    /// the item highlighted then with the modifiers it was pressed with, not those held in the
    /// frame it's taken (Ctrl pressed after it; 2026-12-03 review: the item wasn't chosen).
    #[test]
    fn a_key_held_for_a_menu_being_drawn_chooses_its_item_whatever_is_held_after() {
        use crate::input::UiInput;
        let ctrl = Modifiers { ctrl: true, ..Modifiers::NONE };
        let key_frame = |h: &mut Harness<Doc>, key: Key, modifiers: Modifiers| {
            h.run(UiInput { events: vec![InputEvent::Key(key)], modifiers, ..Default::default() });
        };
        for key in [Key::Enter, Key::Space] {
            // A menu bar's: Enter on its title opens it, and the key after waits for it
            let mut h = Harness::new_state(bar_app, Doc::default());
            h.press(Key::Tab).press(Key::F10);
            assert_eq!(focused(&h), "File");
            key_frame(&mut h, Key::Enter, Modifiers::NONE);
            key_frame(&mut h, key, Modifiers::NONE);
            assert!(h.state().log.is_empty(), "{key:?} waits for the menu to be drawn");
            h.hold(ctrl).steps(3);
            assert_eq!(h.state().log, ["new"], "{key:?} chose the first item");
            assert!(h.query(Role::Menu, "File").is_none(), "and the menu closed");
            // A submenu's: Right opens it, and the key after it in its frame waits for it
            let mut h = Harness::new_state(app, Doc::default());
            h.press(Key::Tab).shortcut(Modifiers::SHIFT, Key::F10).press(Key::End).press(Key::Up);
            assert_eq!(focused(&h), "Share");
            h.ctx().whole_input = true;
            h.run(UiInput { events: vec![InputEvent::Key(Key::Right), InputEvent::Key(key)], ..Default::default() });
            assert!(h.state().log.is_empty(), "{key:?} waits for the submenu to be drawn");
            h.hold(ctrl).steps(3);
            assert_eq!(h.state().log, ["email"], "{key:?} chose the submenu's first item");
        }
    }

    fn nested_app(ui: &mut Ui, s: &mut Doc) {
        let r = ui.button("Document");
        ui.context_menu(&r, |ui| {
            ui.menu_item("Cut");
            ui.submenu("Share", |ui| {
                ui.menu_item("Email");
                ui.submenu("More", |ui| {
                    if ui.menu_item("Deep").clicked() {
                        s.log.push("deep");
                    }
                    ui.menu_item("Deeper");
                });
            });
            ui.menu_item("Delete");
        });
        ui.button("Elsewhere");
    }

    /// What `keys` do after `setup`, pressed in one frame and one frame each: what was chosen,
    /// Word wrap, what has focus, and the menus open. In one frame both as the context gives
    /// them (a key a frame) and all in the frame (the menus' own order).
    fn in_one_frame_and_apart(app: fn(&mut Ui, &mut Doc), setup: impl Fn(&mut Harness<Doc>), keys: &[Key]) {
        let run = |together: bool, whole: bool| {
            let mut h = Harness::new_state(app, Doc::default());
            setup(&mut h);
            if together {
                h.ctx().whole_input = whole;
                h.events(keys.iter().map(|&k| InputEvent::Key(k)).collect(), Modifiers::NONE);
            } else {
                for &k in keys {
                    h.press(k);
                }
            }
            // (Keys after one that opens or closes a level wait for it to be drawn)
            h.steps(6);
            let menus: Vec<String> = h.all(Role::Menu).iter().map(|n| n.label.clone()).collect();
            (h.state().log.clone(), h.state().wrap, focused(&h), menus)
        };
        let apart = run(false, false);
        assert_eq!(run(true, false), apart, "{keys:?} in one frame as one frame each");
        assert_eq!(run(true, true), apart, "{keys:?} all in one frame as one frame each");
    }

    #[test]
    fn keys_on_a_bar_title_in_one_frame_act_in_order_with_enter_and_space() {
        let at_file = |h: &mut Harness<Doc>| {
            h.press(Key::Tab).press(Key::F10);
            assert_eq!(focused(h), "File");
        };
        // Escape leaves the bar, and Enter is for what focus went back to; Right moves on,
        // and Enter or Space opens the menu moved to
        for keys in [[Key::Escape, Key::Enter].as_slice(), &[Key::Escape, Key::Space], &[Key::Right, Key::Enter], &[Key::Right, Key::Right, Key::Enter], &[Key::Left, Key::Space, Key::Down]] {
            in_one_frame_and_apart(bar_app, at_file, keys);
        }
    }

    #[test]
    fn keys_pressed_in_one_frame_act_in_the_order_pressed() {
        let open = |h: &mut Harness<Doc>| {
            h.press(Key::Tab).shortcut(Modifiers::SHIFT, Key::F10);
        };
        // Two Downs move two items, and Enter chooses the one they reached
        in_one_frame_and_apart(app, open, &[Key::Down, Key::Down, Key::Enter]);
        let mut h = Harness::new_state(app, Doc::default());
        open(&mut h);
        // (A frame takes every key it's given, not one: the widget's own order)
        h.ctx().whole_input = true;
        h.events(vec![InputEvent::Key(Key::Down), InputEvent::Key(Key::Down), InputEvent::Key(Key::Enter)], Modifiers::NONE);
        assert!(h.state().wrap, "Word wrap chosen");
        // End then Up: the item before the last
        in_one_frame_and_apart(app, open, &[Key::End, Key::Up]);
        let mut h = Harness::new_state(app, Doc::default());
        open(&mut h);
        h.events(vec![InputEvent::Key(Key::End), InputEvent::Key(Key::Up)], Modifiers::NONE);
        assert_eq!(focused(&h), "Share");
        // Right into a submenu, then Down within it
        let at_share = |h: &mut Harness<Doc>| {
            open(h);
            h.type_text("s");
        };
        in_one_frame_and_apart(app, at_share, &[Key::Right, Key::Down]);
        let mut h = Harness::new_state(app, Doc::default());
        at_share(&mut h);
        h.events(vec![InputEvent::Key(Key::Right), InputEvent::Key(Key::Down)], Modifiers::NONE);
        h.steps(2);
        assert_eq!(focused(&h), "Link");
        // Left, Left out of nested submenus; and Escape, Escape, Down
        let at_deep = |h: &mut Harness<Doc>| {
            h.press(Key::Tab).shortcut(Modifiers::SHIFT, Key::F10);
            h.press(Key::Down).press(Key::Right).press(Key::Down).press(Key::Right);
        };
        in_one_frame_and_apart(nested_app, at_deep, &[Key::Left, Key::Left, Key::Down]);
        in_one_frame_and_apart(nested_app, at_deep, &[Key::Escape, Key::Escape, Key::Escape]);
        in_one_frame_and_apart(nested_app, at_deep, &[Key::Down, Key::Enter]);
        let mut h = Harness::new_state(nested_app, Doc::default());
        at_deep(&mut h);
        assert_eq!(focused(&h), "Deep");
        h.events(vec![InputEvent::Key(Key::Left), InputEvent::Key(Key::Left), InputEvent::Key(Key::Down)], Modifiers::NONE);
        h.steps(2);
        assert_eq!(focused(&h), "Delete");
        assert!(h.query(Role::Menu, "Share").is_none());
        // Keys after a menu's Escape are the app's
        in_one_frame_and_apart(app, open, &[Key::Escape, Key::Tab]);
    }

    #[test]
    fn keys_pressed_in_one_frame_move_along_the_menu_bar_in_order() {
        let at_file = |h: &mut Harness<Doc>| {
            h.press(Key::Tab).press(Key::F10);
        };
        // Along the titles, then into a menu and down it
        in_one_frame_and_apart(bar_app, at_file, &[Key::Right, Key::Right]);
        in_one_frame_and_apart(bar_app, at_file, &[Key::Right, Key::Down, Key::Down]);
        // Along the open menus, and back
        in_one_frame_and_apart(bar_app, at_file, &[Key::Down, Key::Right, Key::Right]);
        in_one_frame_and_apart(bar_app, at_file, &[Key::Down, Key::Right, Key::Left, Key::Left]);
        // Out of the menu and along the titles
        in_one_frame_and_apart(bar_app, at_file, &[Key::Down, Key::Escape, Key::Right]);
        let mut h = Harness::new_state(bar_app, Doc::default());
        at_file(&mut h);
        // (A frame takes every key it's given, not one: the widget's own order)
        h.ctx().whole_input = true;
        h.events(vec![InputEvent::Key(Key::Right), InputEvent::Key(Key::Right)], Modifiers::NONE);
        assert_eq!(focused(&h), "View");
        h.press(Key::Left);
        h.events(vec![InputEvent::Key(Key::Down), InputEvent::Key(Key::Down)], Modifiers::NONE);
        h.steps(4);
        assert_eq!(focused(&h), "Copy");
        h.events(vec![InputEvent::Key(Key::Right), InputEvent::Key(Key::Right)], Modifiers::NONE);
        h.steps(4);
        assert_eq!(focused(&h), "New", "two menus along, round to File");
    }

    /// A menu bar with File (New) and Edit (Cut, Copy), a button, and the app's own Escape and
    /// Down.
    fn bar_and_app_keys(ui: &mut Ui, s: &mut Doc) {
        ui.menu_bar(|ui| {
            ui.menu("File", |ui| {
                if ui.menu_item("New").clicked() {
                    s.log.push("new");
                }
            });
            ui.menu("Edit", |ui| {
                if ui.menu_item("Cut").clicked() {
                    s.log.push("cut");
                }
                if ui.menu_item("Copy").clicked() {
                    s.log.push("copy");
                }
            });
        });
        ui.button("Body");
        if ui.shortcut(Modifiers::NONE, Key::Escape) {
            s.log.push("app-esc");
        }
        if ui.shortcut(Modifiers::NONE, Key::Down) {
            s.log.push("app-down");
        }
    }

    #[test]
    fn keys_in_the_frame_a_click_opens_a_bar_menu_from_a_title_are_the_menus() {
        use crate::input::{ButtonState, UiInput};
        // (A frame given a click and keys together, as only a frame taking all its input
        // sees them: frames from `begin_frame` give a click a frame of its own)
        let run = |key: Key, together: bool| {
            let mut h = Harness::new_state(bar_and_app_keys, Doc::default());
            h.press(Key::Tab).press(Key::F10);
            assert_eq!(focused(&h), "File");
            h.ctx().whole_input = true;
            let p = h.get(Role::MenuItem, "Edit").rect.center();
            let click = ButtonState { down: false, pressed: true, released: true };
            let key = vec![InputEvent::Key(key)];
            if together {
                h.run(UiInput { pointer: Some(p), primary: click, events: key, ..Default::default() });
            } else {
                h.run(UiInput { pointer: Some(p), primary: click, ..Default::default() });
                h.run(UiInput { pointer: Some(p), events: key, ..Default::default() });
            }
            h.steps(3);
            (h.state().log.clone(), h.all(Role::Menu).len(), focused(&h))
        };
        assert_eq!(run(Key::Escape, false), (vec![], 0, "Edit".to_string()));
        assert_eq!(run(Key::Down, false), (vec![], 1, "Cut".to_string()));
        for key in [Key::Escape, Key::Down] {
            assert_eq!(run(key, true), run(key, false), "{key:?}");
        }
    }

    /// Whether `r` is all in the 400 by 300 window (seen, not past an edge).
    fn in_window(r: crate::geom::Rect) -> bool {
        r.min.x >= -0.5 && r.min.y >= -0.5 && r.max.x <= 400.5 && r.max.y <= 300.5
    }

    /// 40 items, `m0` to `m39`, the one chosen logged.
    fn long_items(ui: &mut Ui, s: &mut Doc) {
        for i in 0..40 {
            if ui.menu_item(&format!("m{i}")).clicked() {
                s.log.push(if i == 30 { "m30" } else { "other" });
            }
        }
    }

    fn long_context_menu(ui: &mut Ui, s: &mut Doc) {
        let b = ui.button("Item");
        ui.context_menu(&b, |ui| {
            if s.wrap {
                ui.submenu("More", |ui| long_items(ui, s));
            } else {
                long_items(ui, s);
            }
        });
    }

    fn long_bar_menu(ui: &mut Ui, s: &mut Doc) {
        ui.menu_bar(|ui| {
            ui.menu("Long", |ui| long_items(ui, s));
        });
        ui.button("Body");
    }

    /// A menu taller than the window (a context menu, a submenu, a menu bar's) is kept in it
    /// and scrolls: the keys move to items past its bottom in sight, and choose them.
    #[test]
    fn a_menu_taller_than_the_window_scrolls_to_the_item_the_keys_move_to() {
        for case in ["context", "submenu", "bar"] {
            let app = if case == "bar" { long_bar_menu } else { long_context_menu };
            let mut h = Harness::new_state(app, Doc { wrap: case == "submenu", ..Doc::default() });
            h.set_size(vec2(400.0, 300.0));
            h.steps(2);
            if case == "bar" {
                h.press(Key::F10);
                h.press(Key::Down);
            } else {
                h.focus(Role::Button, "Item");
                h.shortcut(Modifiers::SHIFT, Key::F10);
            }
            h.steps(2);
            if case == "submenu" {
                assert_eq!(focused(&h), "More");
                h.press(Key::Right);
                h.steps(2);
            }
            assert_eq!(focused(&h), "m0", "{case}");
            for _ in 0..30 {
                h.press(Key::Down);
            }
            h.steps(2);
            let f = h.focused().unwrap();
            assert_eq!(f.label, "m30", "{case}");
            assert!(in_window(f.rect), "{case}: m30 is in sight: {:?}", f.rect);
            assert!(!f.offscreen, "{case}");
            assert!(h.get(Role::MenuItem, "m0").offscreen, "{case}: scrolled past the first");
            let menu = if case == "submenu" { "More" } else if case == "bar" { "Long" } else { "" };
            assert!(in_window(h.get(Role::Menu, menu).rect), "{case}: the menu is in the window");
            h.press(Key::Enter);
            assert_eq!(h.state().log, ["m30"], "{case}");
        }
    }

    /// A menu scrolled by the wheel, then not scrolling (the window grew), starts scrolling again
    /// from its top as the window shrinks back, its highlighted item in view, not from where the
    /// wheel left it (2026-12-03: its scroll area kept its offset while it wasn't drawn).
    #[test]
    fn a_menu_scrolling_again_starts_from_its_top() {
        let mut h = Harness::new_state(long_context_menu, Doc::default());
        h.set_size(vec2(400.0, 300.0));
        h.steps(2);
        h.focus(Role::Button, "Item");
        h.shortcut(Modifiers::SHIFT, Key::F10);
        h.steps(2);
        assert_eq!(focused(&h), "m0");
        let over = h.get(Role::Menu, "").rect.center();
        h.hover_at(over);
        h.scroll_at(over, vec2(0.0, -400.0));
        h.steps(2);
        assert!(h.get(Role::MenuItem, "m0").offscreen, "the wheel scrolled it away");
        h.set_size(vec2(400.0, 4000.0));
        h.steps(3);
        assert!(h.query(Role::ScrollView, "").is_none(), "not scrolling");
        h.set_size(vec2(400.0, 300.0));
        h.steps(3);
        assert!(h.query(Role::ScrollView, "").is_some(), "scrolling again");
        assert!(!h.get(Role::MenuItem, "m0").offscreen, "in view");
        assert_eq!(focused(&h), "m0");
    }

    /// In a menu that scrolls (a context menu, a submenu, a menu bar's), the item highlighted
    /// from the keyboard and then scrolled out of view by the wheel still takes Enter and Space,
    /// and Down moves on from it, brought into view (2026-12-03, a fuzz: Enter did nothing on a
    /// submenu's item the wheel had scrolled away).
    #[test]
    fn keys_act_on_the_highlighted_item_of_a_menu_scrolled_out_of_view() {
        for case in ["context", "submenu", "bar"] {
            for key in [Key::Enter, Key::Space, Key::Down] {
                let app = if case == "bar" { long_bar_menu } else { long_context_menu };
                let mut h = Harness::new_state(app, Doc { wrap: case == "submenu", ..Doc::default() });
                h.set_size(vec2(400.0, 300.0));
                h.steps(2);
                if case == "bar" {
                    h.press(Key::F10);
                    h.press(Key::Down);
                } else {
                    h.focus(Role::Button, "Item");
                    h.shortcut(Modifiers::SHIFT, Key::F10);
                }
                h.steps(2);
                if case == "submenu" {
                    h.press(Key::Right);
                    h.steps(2);
                }
                let menu = if case == "submenu" { "More" } else if case == "bar" { "Long" } else { "" };
                // (The pointer rests over the menu first, so the wheel turning there points at
                // nothing new)
                let over = h.get(Role::Menu, menu).rect.center();
                h.hover_at(over);
                h.steps(2);
                for _ in 0..30 {
                    h.press(Key::Down);
                }
                h.press(Key::Home);
                h.steps(2);
                assert_eq!(focused(&h), "m0", "{case}");
                assert!(!h.get(Role::MenuItem, "m0").offscreen, "{case}");
                h.scroll_at(over, vec2(0.0, -400.0));
                h.steps(2);
                assert!(h.get(Role::MenuItem, "m0").offscreen, "{case}: the wheel scrolled it away");
                assert_eq!(focused(&h), "m0", "{case}");
                h.press(key);
                h.steps(2);
                if key == Key::Down {
                    let f = h.focused().unwrap();
                    assert_eq!(f.label, "m1", "{case}");
                    assert!(!f.offscreen && in_window(f.rect), "{case}: m1 is brought into view: {:?}", f.rect);
                    assert!(h.query(Role::Menu, menu).is_some(), "{case}: still open");
                } else {
                    assert_eq!(h.state().log, ["other"], "{case} {key:?}: m0 chosen");
                    assert!(h.query(Role::Menu, menu).is_none(), "{case} {key:?}: the menu closed");
                }
            }
        }
    }

    /// Enter or Right on a submenu's item scrolled out of view opens its submenu, the item
    /// brought into view.
    #[test]
    fn a_submenu_item_scrolled_out_of_view_opens_from_the_keys() {
        for key in [Key::Enter, Key::Right] {
            let mut h = Harness::new_state(submenus, Doc::default());
            h.set_size(vec2(400.0, 300.0));
            h.steps(2);
            h.focus(Role::Button, "Item");
            h.shortcut(Modifiers::SHIFT, Key::F10);
            h.steps(2);
            let over = h.get(Role::Menu, "").rect.center();
            h.hover_at(over);
            h.steps(2);
            h.press(Key::Home);
            h.steps(2);
            assert_eq!(focused(&h), "s0");
            h.scroll_at(over, vec2(0.0, -400.0));
            h.steps(2);
            assert!(h.get(Role::MenuItem, "s0").offscreen, "the wheel scrolled it away");
            h.press(key);
            h.steps(3);
            assert!(h.query(Role::Menu, "s0").is_some(), "{key:?}: its submenu opened");
            assert_eq!(focused(&h), "x0-0", "{key:?}");
            assert!(!h.get(Role::MenuItem, "s0").offscreen, "{key:?}: the item is in view");
        }
    }

    /// A menu opened from a widget partly past the window's left edge starts in the window.
    #[test]
    fn a_menu_opened_at_the_window_s_left_edge_is_kept_in_it() {
        let mut h = Harness::new(|ui| {
            let rect = crate::geom::Rect::from_min_size(vec2(-60.0, 40.0), vec2(100.0, 24.0));
            let id = ui.make_id("edge");
            let r = ui.interact(rect, id, crate::ui::Sense::CLICK);
            ui.access(&r, Role::Button, "Edge");
            ui.context_menu(&r, |ui| {
                ui.menu_item("Copy");
            });
        });
        h.set_size(vec2(400.0, 300.0));
        h.focus(Role::Button, "Edge");
        h.shortcut(Modifiers::SHIFT, Key::F10);
        h.steps(2);
        assert_eq!(focused(&h), "Copy");
        assert!(in_window(h.get(Role::Menu, "").rect), "{:?}", h.get(Role::Menu, "").rect);
    }

    /// A menu opened from a widget above the window's top (scrolled out of it, focus still on
    /// it) starts in the window, its first item in sight (2026-12-03: it opened above the
    /// window).
    #[test]
    fn a_menu_opened_from_a_widget_above_the_window_is_kept_in_it() {
        let mut h = Harness::new(|ui| {
            let rect = crate::geom::Rect::from_min_size(vec2(40.0, -100.0), vec2(100.0, 24.0));
            let id = ui.make_id("above");
            let r = ui.interact(rect, id, crate::ui::Sense::CLICK);
            ui.access(&r, Role::Button, "Above");
            ui.context_menu(&r, |ui| {
                for i in 0..5 {
                    ui.menu_item(&format!("m{i}"));
                }
            });
        });
        h.set_size(vec2(400.0, 300.0));
        h.focus(Role::Button, "Above");
        h.shortcut(Modifiers::SHIFT, Key::F10);
        h.steps(2);
        assert_eq!(focused(&h), "m0");
        assert!(!h.get(Role::MenuItem, "m0").offscreen);
        assert!(in_window(h.get(Role::Menu, "").rect), "{:?}", h.get(Role::Menu, "").rect);
    }

    fn submenus(ui: &mut Ui, _: &mut Doc) {
        let b = ui.button("Item");
        ui.context_menu(&b, |ui| {
            for i in 0..30 {
                ui.submenu(&format!("s{i}"), |ui| {
                    for j in 0..4 {
                        ui.menu_item(&format!("x{i}-{j}"));
                    }
                });
            }
        });
    }

    /// A submenu with no room to the right of its menu opens on the left, never over its menu
    /// (where the next click would choose an item of the menu under it, 2026-12-03); one with no
    /// room on either side opens on the roomier and is kept in the window.
    #[test]
    fn a_submenu_with_no_room_on_the_right_opens_on_the_left_of_its_menu() {
        let at_right = |ui: &mut Ui, s: &mut f32| {
            ui.horizontal(|ui| {
                ui.add_space(*s);
                let b = ui.button("Item");
                ui.context_menu(&b, |ui| {
                    ui.menu_item("First");
                    ui.submenu("More", |ui| {
                        ui.menu_item("Deep");
                    });
                });
            });
        };
        for (space, width, side) in [(20.0, 460.0, "right"), (330.0, 460.0, "left"), (110.0, 300.0, "either")] {
            let mut h = Harness::new_state(at_right, space);
            h.set_size(vec2(width, 300.0));
            h.steps(2);
            h.right_click(Role::Button, "Item");
            h.steps(3);
            h.hover(Role::MenuItem, "More");
            rest(&mut h);
            h.steps(4);
            let menu = h.get(Role::Menu, "").rect;
            let sub = h.get(Role::Menu, "More").rect;
            let inside = sub.min.x >= -0.5 && sub.max.x <= width + 0.5;
            assert!(inside, "{side}: in the window: {sub:?}");
            match side {
                "right" => assert!(sub.min.x >= menu.max.x, "{side}: {sub:?} right of {menu:?}"),
                "left" => assert!(sub.max.x <= menu.min.x, "{side}: {sub:?} left of {menu:?}"),
                _ => {
                    // (Neither fits: the roomier side, kept in the window)
                    let (left, right) = (menu.min.x - 4.0, width - menu.max.x - 4.0);
                    assert!(left < sub.width() && right < sub.width(), "{side}: neither side fits {sub:?} beside {menu:?}");
                    assert_eq!(sub.center().x > menu.center().x, right > left, "{side}: on the roomier side: {sub:?} beside {menu:?}");
                }
            }
        }
    }

    /// A submenu opened from an item scrolled partly above its menu's top (and the window's)
    /// starts in the window.
    #[test]
    fn a_submenu_of_an_item_scrolled_partly_out_of_view_is_kept_in_the_window() {
        let mut h = Harness::new_state(submenus, Doc::default());
        h.set_size(vec2(400.0, 300.0));
        h.steps(2);
        h.right_click(Role::Button, "Item");
        h.steps(3);
        let menu = h.get(Role::Menu, "").rect;
        h.scroll_at(menu.center(), vec2(0.0, -100.0));
        h.steps(3);
        let item = h.all(Role::MenuItem).into_iter().find(|it| it.rect.min.y < 8.0 && it.rect.max.y > 10.0).expect("an item partly out of view");
        h.hover_at(vec2(item.rect.center().x, item.rect.max.y - 1.0));
        rest(&mut h);
        h.steps(4);
        let sub = h.get(Role::Menu, &item.label).rect;
        assert!(in_window(sub), "{:?}", sub);
    }

    /// A slider's fine adjustment, dragged with the secondary button and let go over it, opens
    /// no context menu; a right click on it does.
    #[test]
    fn a_secondary_drag_let_go_over_its_widget_opens_no_context_menu() {
        use crate::input::{ButtonState, UiInput};
        let mut h = Harness::new_state(
            |ui, s: &mut (f32, crate::Rect)| {
                let r = ui.slider(&mut s.0, 0.0..=100.0, "Volume");
                s.1 = r.rect;
                ui.context_menu(&r, |ui| {
                    ui.menu_item("Reset");
                });
            },
            (50.0, crate::Rect::NOTHING),
        );
        h.step();
        let at = h.state().1.center();
        let sec = |b: ButtonState, p| UiInput { pointer: Some(p), secondary: b, ..Default::default() };
        h.hover_at(at);
        h.run(sec(ButtonState { down: true, pressed: true, released: false }, at));
        h.run(sec(ButtonState { down: true, pressed: false, released: false }, at + vec2(60.0, 0.0)));
        h.run(sec(ButtonState { down: false, pressed: false, released: true }, at + vec2(60.0, 0.0)));
        h.step();
        assert_ne!(h.state().0, 50.0, "adjusted");
        assert!(h.query(Role::Menu, "").is_none(), "no menu");
        h.right_click(Role::Slider, "Volume");
        assert!(h.query(Role::Menu, "").is_some(), "a right click opens it");
    }

    #[derive(Default)]
    struct Page {
        presses: usize,
    }

    /// A menu bar over a page of buttons that scrolls, each with a context menu.
    fn page(ui: &mut Ui, s: &mut Page) {
        ui.menu_bar(|ui| {
            ui.menu("File", |ui| {
                ui.menu_item("New");
            });
        });
        ui.scroll_area("page", f32::INFINITY, |ui| {
            for i in 0..30 {
                let b = ui.button(&format!("b{i}"));
                if b.clicked() {
                    s.presses += 1;
                }
                ui.context_menu(&b, |ui| {
                    ui.menu_item("Open");
                });
            }
        });
    }

    /// Focus given back as a menu closes, or as the keys leave the menu bar, is scrolled into
    /// view, so the keys reach it (2026-12-03: the window shrank while the menu was open, and
    /// Enter on the button focus went back to, out of view, did nothing).
    #[test]
    fn focus_given_back_as_a_menu_closes_is_scrolled_into_view() {
        type Leave = fn(&mut Harness<Page>);
        let ways: [(&str, Leave, Leave); 3] = [
            ("Escape closing a context menu", |h| {
                h.shortcut(Modifiers::SHIFT, Key::F10);
            }, |h| {
                h.press(Key::Escape);
            }),
            ("Escape leaving the bar", |h| {
                h.press(Key::F10);
            }, |h| {
                h.press(Key::Escape);
            }),
            ("F10 leaving the bar", |h| {
                h.press(Key::F10);
            }, |h| {
                h.press(Key::F10);
            }),
        ];
        for (way, open, leave) in ways {
            let mut h = Harness::new_state(page, Page::default());
            h.set_size(vec2(400.0, 600.0));
            h.steps(2);
            h.focus(Role::Button, "b12");
            open(&mut h);
            h.steps(2);
            assert_ne!(focused(&h), "b12", "{way}: in the menu");
            h.set_size(vec2(400.0, 200.0));
            h.steps(2);
            leave(&mut h);
            h.steps(2);
            assert_eq!(focused(&h), "b12", "{way}");
            assert!(!h.get(Role::Button, "b12").offscreen, "{way}: in view");
            h.press(Key::Enter);
            h.steps(2);
            assert_eq!(h.state().presses, 1, "{way}: Enter pressed it");
        }
    }

    struct Stream {
        items: usize,
        stop_at: usize,
    }

    fn stream(ui: &mut Ui, s: &mut Stream) {
        if s.items < s.stop_at {
            s.items += 1;
        }
        let n = s.items;
        ui.menu_bar(|ui| {
            ui.menu("File", |ui| {
                for i in 0..n {
                    ui.menu_item(&format!("item {i}"));
                }
            });
        });
    }

    /// A menu that grew for more frames than it's drawn again for, and stopped in the frame it
    /// first went past the window's bottom, is drawn again, scrolling, in the window (2026-12-03:
    /// it was left past the window's bottom, nothing drawing it again).
    #[test]
    fn a_menu_that_stops_growing_as_it_passes_the_window_is_drawn_again_in_it() {
        let size = vec2(400.0, 800.0);
        let opened = |stop_at: usize| {
            let mut h = Harness::new_state(stream, Stream { items: 0, stop_at });
            h.set_size(size);
            h.step();
            // (From the keys, so no pointer over it has it drawn again for a tooltip)
            h.press(Key::F10).press(Key::Down);
            h
        };
        // The first count of items taller than the window, from a menu growing an item a frame
        let mut h = opened(100);
        let start = h.state().items;
        let mut over = None;
        while over.is_none() {
            h.step();
            if h.get(Role::Menu, "File").rect.height() > size.y + 0.5 {
                over = Some(h.state().items);
            }
            assert!(h.state().items < 100);
        }
        let over = over.unwrap();
        assert!(over > start + super::super::dialog::SETTLE as usize + 1, "grew for longer than it settles for");
        // Growing as far, and stopping there; then drawn while a frame is asked for
        let mut h = opened(over);
        while h.state().items < over {
            h.step();
        }
        let mut frames = 0;
        while h.output().needs_repaint {
            h.step();
            frames += 1;
            assert!(frames < 20, "it settles");
        }
        let m = h.get(Role::Menu, "File").rect;
        assert!(m.min.y >= -0.5 && m.max.y <= size.y + 0.5, "in the window: {m:?}");
        assert!(h.query(Role::ScrollView, "").is_some(), "it scrolls");
    }

    #[derive(Default)]
    struct Long {
        bar: bool,
    }

    /// A button with a context menu of forty items, the first a submenu of forty more, and a menu
    /// bar's menu of forty when `bar`.
    fn long_menus(ui: &mut Ui, s: &mut Long) {
        if s.bar {
            ui.menu_bar(|ui| {
                ui.menu("Long", |ui| {
                    for i in 0..40 {
                        ui.menu_item(&format!("m{i}"));
                    }
                });
            });
        }
        let b = ui.button("Item");
        ui.context_menu(&b, |ui| {
            ui.submenu("More", |ui| {
                for i in 0..40 {
                    ui.menu_item(&format!("s{i}"));
                }
            });
            for i in 0..40 {
                ui.menu_item(&format!("m{i}"));
            }
        });
    }

    /// A context menu scrolled by the wheel, closed, and opened again by a right-click starts at
    /// its top, as it did the first time.
    #[test]
    fn a_context_menu_opened_again_starts_at_its_top() {
        let mut h = Harness::new_state(long_menus, Long::default());
        h.set_size(vec2(400.0, 300.0));
        h.steps(2);
        h.right_click(Role::Button, "Item");
        h.steps(3);
        assert!(!h.get(Role::MenuItem, "m0").offscreen, "opens at its top");
        let over = h.get(Role::Menu, "").rect.center();
        h.hover_at(over);
        h.scroll_at(over, vec2(0.0, -400.0));
        h.steps(2);
        assert!(h.get(Role::MenuItem, "m0").offscreen, "the wheel scrolled it");
        h.press(Key::Escape);
        h.steps(2);
        assert!(h.query(Role::Menu, "").is_none(), "closed");
        h.right_click(Role::Button, "Item");
        h.steps(3);
        assert!(!h.get(Role::MenuItem, "m0").offscreen, "opened again at its top");
    }

    /// A menu bar's menu scrolled, closed, and opened again by its title starts at its top.
    #[test]
    fn a_menu_bar_menu_opened_again_starts_at_its_top() {
        let mut h = Harness::new_state(long_menus, Long { bar: true });
        h.set_size(vec2(400.0, 300.0));
        h.steps(2);
        h.click(Role::MenuItem, "Long");
        h.steps(3);
        assert!(!h.get(Role::MenuItem, "m0").offscreen, "opens at its top");
        let over = h.get(Role::Menu, "Long").rect.center();
        h.hover_at(over);
        h.scroll_at(over, vec2(0.0, -400.0));
        h.steps(2);
        assert!(h.get(Role::MenuItem, "m0").offscreen, "the wheel scrolled it");
        h.press(Key::Escape);
        h.steps(2);
        h.press(Key::Escape);
        h.steps(2);
        assert!(h.query(Role::Menu, "Long").is_none(), "closed");
        h.click(Role::MenuItem, "Long");
        h.steps(3);
        assert!(!h.get(Role::MenuItem, "m0").offscreen, "opened again at its top");
    }

    /// A submenu scrolled, closed by the pointer moving to another item, and opened again starts
    /// at its top.
    #[test]
    fn a_submenu_opened_again_starts_at_its_top() {
        let mut h = Harness::new_state(long_menus, Long::default());
        h.set_size(vec2(400.0, 300.0));
        h.steps(2);
        h.right_click(Role::Button, "Item");
        h.steps(2);
        h.hover(Role::MenuItem, "More");
        rest(&mut h);
        h.steps(3);
        assert!(!h.get(Role::MenuItem, "s0").offscreen, "opens at its top");
        let over = h.get(Role::Menu, "More").rect.center();
        h.hover_at(over);
        h.scroll_at(over, vec2(0.0, -400.0));
        h.steps(2);
        assert!(h.get(Role::MenuItem, "s0").offscreen, "the wheel scrolled it");
        h.hover(Role::MenuItem, "m0");
        h.steps(2);
        assert!(h.query(Role::Menu, "More").is_none(), "closed");
        h.hover(Role::MenuItem, "More");
        rest(&mut h);
        h.steps(3);
        assert!(!h.get(Role::MenuItem, "s0").offscreen, "opened again at its top");
    }

    /// A screen reader's focus put on a menu item highlights it: the keys move on from it and
    /// act on it, and one out of view is brought into view.
    #[test]
    fn a_screen_reader_focusing_a_menu_item_highlights_it() {
        let mut h = Harness::new_state(|ui, s: &mut Vec<String>| {
            let r = ui.button("Doc");
            ui.context_menu(&r, |ui| {
                for i in 0..40 {
                    if ui.menu_item(&format!("m{i}")).clicked() {
                        s.push(format!("m{i}"));
                    }
                }
            });
        }, Vec::new());
        h.set_size(vec2(400.0, 300.0));
        h.steps(2);
        h.request(Role::Button, "Doc", AccessAction::ShowContextMenu);
        h.steps(3);
        assert_eq!(focused(&h), "m0");
        h.request(Role::MenuItem, "m3", AccessAction::Focus);
        h.steps(2);
        h.press(Key::Down);
        h.steps(2);
        assert_eq!(focused(&h), "m4", "moved on from the item focused");
        h.press(Key::Enter);
        h.steps(2);
        assert_eq!(*h.state(), ["m4"]);
        // One out of view
        h.request(Role::Button, "Doc", AccessAction::ShowContextMenu);
        h.steps(3);
        assert!(h.get(Role::MenuItem, "m30").offscreen, "out of view");
        h.request(Role::MenuItem, "m30", AccessAction::Focus);
        h.steps(2);
        assert!(!h.get(Role::MenuItem, "m30").offscreen, "brought into view");
        h.press(Key::Enter);
        h.steps(2);
        assert_eq!(*h.state(), ["m4", "m30"]);
    }
}
