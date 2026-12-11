//! Key bindings people can change: an app's shortcuts as named actions, each with its default bindings and where it
//! applies (its scope), and the bindings a person set in their place. A screen asks for an action
//! (`Ui::action("files.find")`), never a key, so what's bound is changed in one place and shown wherever the action is
//! (`Keymap::label`). A binding is one key with its modifiers ("Ctrl+S") or a chord of two ("Ctrl+K Ctrl+0").
//!
//! Bindings are written with "Ctrl" for the key shortcuts use, Command on macOS (`Modifiers::command`), so one saved on
//! one system reads correctly on another; `label` shows "Cmd" on macOS. "Control" is the Control key itself, on macOS
//! too.

use crate::input::{Key, Modifiers};
use std::collections::HashMap;
use std::fmt;

/// How long a chord's first key waits for its second.
pub const CHORD_WAIT: f64 = 1.5;

/// A key with the modifiers held.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct KeyChord {
    pub mods: Modifiers,
    pub key: Key,
}

impl KeyChord {
    /// `key` with `mods` held, as an adapter gives them for a key pressed or as a binding is written. Off macOS,
    /// Control is the key shortcuts use (`Modifiers::command`), so Control held with it says nothing more and is left
    /// out: the keys pressed and the same keys written are one chord, written once ("Ctrl+S").
    pub fn new(mut mods: Modifiers, key: Key) -> KeyChord {
        if mods.command && !cfg!(target_os = "macos") {
            mods.ctrl = false;
        }
        KeyChord { mods, key }
    }

    /// Whether `pressed` (what's held now) presses this.
    pub fn pressed_by(&self, mods: Modifiers, key: Key) -> bool {
        self.key == key && mods.matches(self.mods)
    }

    /// The chord as people write it: "Ctrl+Shift+F" (`mac`: "Cmd+Shift+F").
    pub fn label(&self, mac: bool) -> String {
        let mut parts: Vec<&str> = Vec::new();
        if self.mods.ctrl {
            parts.push("Control");
        }
        if self.mods.command {
            parts.push(if mac { "Cmd" } else { "Ctrl" });
        }
        if self.mods.alt {
            parts.push(if mac { "Option" } else { "Alt" });
        }
        if self.mods.shift {
            parts.push("Shift");
        }
        let key = key_name(self.key);
        parts.push(&key);
        parts.join("+")
    }

    /// Reads "Ctrl+Shift+F" (also "Cmd", "Option", "Control"; any case), or None.
    pub fn parse(text: &str) -> Option<KeyChord> {
        let mut mods = Modifiers::NONE;
        let parts: Vec<&str> = text.split('+').map(str::trim).collect();
        // ("Ctrl++" is Ctrl and the + key)
        let (keys, last) = match parts.as_slice() {
            [rest @ .., "", ""] => (rest, "+"),
            [rest @ .., last] => (rest, *last),
            [] => return None,
        };
        for m in keys {
            match m.to_lowercase().as_str() {
                "ctrl" | "cmd" | "command" | "meta" => mods.command = true,
                "control" => mods.ctrl = true,
                "alt" | "option" | "opt" => mods.alt = true,
                "shift" => mods.shift = true,
                _ => return None,
            }
        }
        Some(KeyChord::new(mods, key_named(last)?))
    }
}

/// One binding: a key, or a chord of two pressed one after the other.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Binding(pub Vec<KeyChord>);

impl Binding {
    pub fn key(mods: Modifiers, key: Key) -> Binding {
        Binding(vec![KeyChord::new(mods, key)])
    }

    /// Reads "Ctrl+K Ctrl+0" (one or two chords, apart by a space), or None.
    pub fn parse(text: &str) -> Option<Binding> {
        let chords: Option<Vec<KeyChord>> = text.split_whitespace().map(KeyChord::parse).collect();
        let chords = chords?;
        (1..=2).contains(&chords.len()).then_some(Binding(chords))
    }

    /// As people write it: "Ctrl+K Ctrl+0".
    pub fn label(&self, mac: bool) -> String {
        self.0.iter().map(|c| c.label(mac)).collect::<Vec<_>>().join(" ")
    }
}

/// Written as `Binding::parse` reads it (as on Windows and Linux: "Ctrl").
impl fmt::Display for Binding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.label(false))
    }
}

/// A key's name in a binding.
pub fn key_name(key: Key) -> String {
    use Key::*;
    let name = match key {
        Left => "Left", Right => "Right", Up => "Up", Down => "Down", Home => "Home", End => "End",
        PageUp => "PageUp", PageDown => "PageDown", Insert => "Insert", Backspace => "Backspace", Delete => "Delete",
        Enter => "Enter", Escape => "Escape", Tab => "Tab", Space => "Space", ContextMenu => "Menu",
        Minus => "-", Equals => "=", Plus => "Plus", Comma => ",", Period => ".", Slash => "/", Backslash => "\\",
        Semicolon => ";", Quote => "'", Backquote => "`", BracketLeft => "[", BracketRight => "]",
        Num0 => "0", Num1 => "1", Num2 => "2", Num3 => "3", Num4 => "4", Num5 => "5", Num6 => "6", Num7 => "7", Num8 => "8", Num9 => "9",
        other => return format!("{other:?}"),
    };
    name.to_string()
}

/// The key named `name` (as `key_name` writes it, letters and F1 to F24 any case), or None.
pub fn key_named(name: &str) -> Option<Key> {
    use Key::*;
    let lower = name.to_lowercase();
    Some(match lower.as_str() {
        "left" => Left, "right" => Right, "up" => Up, "down" => Down, "home" => Home, "end" => End,
        "pageup" => PageUp, "pagedown" => PageDown, "insert" => Insert, "backspace" => Backspace, "delete" | "del" => Delete,
        "enter" | "return" => Enter, "escape" | "esc" => Escape, "tab" => Tab, "space" => Space, "menu" => ContextMenu,
        "plus" => Plus,
        _ if lower.len() > 1 && lower.starts_with('f') => Key::function(lower[1..].parse().ok()?)?,
        _ if name.chars().count() == 1 => Key::from_char(name.chars().next()?)?,
        _ => return None,
    })
}

/// An action people can bind: its id (`files.find`), its name (Find), where it applies (its scope: `everywhere`, or a
/// screen's, `files`), and its default bindings.
#[derive(Clone, Debug, PartialEq)]
pub struct Action {
    pub id: String,
    pub name: String,
    pub scope: String,
    pub defaults: Vec<Binding>,
}

impl Action {
    /// `defaults` as written ("Ctrl+F", "Ctrl+K Ctrl+0"); one that can't be read is left out.
    pub fn new(id: &str, name: &str, scope: &str, defaults: &[&str]) -> Action {
        Action { id: id.to_string(), name: name.to_string(), scope: scope.to_string(), defaults: defaults.iter().filter_map(|d| Binding::parse(d)).collect() }
    }
}

/// What a key press did (`Keymap::press`).
#[derive(Clone, Debug, PartialEq)]
pub enum Press {
    /// It's this action's.
    Action(String),
    /// It began a chord: the next key may finish it.
    Chord,
    /// It's no action's.
    None,
}

/// The actions, the bindings people set in place of their defaults, and a chord begun.
#[derive(Clone, Debug, Default)]
pub struct Keymap {
    actions: Vec<Action>,
    custom: HashMap<String, Vec<Binding>>,
    /// A chord's first key pressed, and when.
    pending: Option<(KeyChord, f64)>,
    /// What the custom bindings were set from (an app's saved value), so they're set again only when it changes.
    pub applied: u64,
}

/// Whether two scopes can take the same key: the same, or either everywhere.
pub fn scopes_meet(a: &str, b: &str) -> bool {
    a == b || a == "everywhere" || b == "everywhere"
}

impl Keymap {
    /// Adds `action`, or replaces the one of its id.
    pub fn register(&mut self, action: Action) {
        match self.actions.iter_mut().find(|a| a.id == action.id) {
            Some(a) => *a = action,
            None => self.actions.push(action),
        }
    }

    pub fn actions(&self) -> &[Action] {
        &self.actions
    }

    pub fn action(&self, id: &str) -> Option<&Action> {
        self.actions.iter().find(|a| a.id == id)
    }

    /// Whether any action is registered (an app registers its own once).
    pub fn is_empty(&self) -> bool {
        self.actions.is_empty()
    }

    /// `id`'s bindings: those set for it, else its defaults.
    pub fn bindings(&self, id: &str) -> Vec<Binding> {
        match self.custom.get(id) {
            Some(set) => set.clone(),
            None => self.action(id).map(|a| a.defaults.clone()).unwrap_or_default(),
        }
    }

    /// Sets `id`'s bindings (none: unbound); its defaults' set back to them is no change of its own.
    pub fn set(&mut self, id: &str, bindings: Vec<Binding>) {
        if self.action(id).is_some_and(|a| a.defaults == bindings) {
            self.custom.remove(id);
        } else {
            self.custom.insert(id.to_string(), bindings);
        }
    }

    /// Puts `id` back to its defaults.
    pub fn reset(&mut self, id: &str) {
        self.custom.remove(id);
    }

    /// Puts every action back to its defaults.
    pub fn reset_all(&mut self) {
        self.custom.clear();
    }

    /// The bindings set in place of defaults, by action, as written.
    pub fn custom(&self) -> HashMap<String, Vec<String>> {
        self.custom.iter().map(|(id, b)| (id.clone(), b.iter().map(Binding::to_string).collect())).collect()
    }

    /// Sets the custom bindings from what `custom` wrote, every other action at its defaults.
    pub fn set_custom(&mut self, custom: &HashMap<String, Vec<String>>) {
        self.custom = custom.iter().map(|(id, b)| (id.clone(), b.iter().filter_map(|b| Binding::parse(b)).collect())).collect();
    }

    /// `id`'s first binding as people write it, on this system ("Ctrl+F", "Cmd+F"), or None when unbound.
    pub fn label(&self, id: &str) -> Option<String> {
        self.bindings(id).first().map(|b| b.label(cfg!(target_os = "macos")))
    }

    /// The actions whose scope meets `scope` with `binding` too, or a chord's first key alone (`id` itself aside).
    pub fn conflicts(&self, id: &str, scope: &str, binding: &Binding) -> Vec<String> {
        self.actions
            .iter()
            .filter(|a| a.id != id && scopes_meet(&a.scope, scope))
            .filter(|a| {
                self.bindings(&a.id).iter().any(|b| {
                    b == binding
                        // (A key that's one action's and another's chord's first: the chord could never be pressed)
                        || (b.0.len() == 1 && binding.0.len() == 2 && b.0[0] == binding.0[0])
                        || (b.0.len() == 2 && binding.0.len() == 1 && b.0[0] == binding.0[0])
                })
            })
            .map(|a| a.id.clone())
            .collect()
    }

    /// A key pressed (with `mods` held) at `now`, among the actions of `scopes`: whose it is, a chord begun, or no
    /// action's. A chord's second key is looked for first, while its first waits (`CHORD_WAIT`).
    pub fn press(&mut self, scopes: &[&str], mods: Modifiers, key: Key, now: f64) -> Press {
        let in_scope = |a: &Action| scopes.contains(&a.scope.as_str()) || a.scope == "everywhere";
        if let Some((first, at)) = self.pending.take()
            && now - at <= CHORD_WAIT
        {
            let mut scoped: Vec<&Action> = self.actions.iter().filter(|a| in_scope(a)).collect();
            scoped.sort_by_key(|a| a.scope == "everywhere");
            let found = scoped.into_iter().find(|a| self.bindings(&a.id).iter().any(|b| b.0.len() == 2 && b.0[0] == first && b.0[1].pressed_by(mods, key)));
            if let Some(a) = found {
                // (An action of everywhere's, asked by a screen of its own: the chord left waiting, so the app's
                // `Ui::action` still sees it; the screen leaves the key alone)
                if a.scope == "everywhere" && !scopes.contains(&"everywhere") {
                    self.pending = Some((first, at));
                }
                return Press::Action(a.id.clone());
            }
            // (Any other key ends the chord, and counts as itself)
        }
        // (A screen's own actions before those everywhere)
        let mut actions: Vec<&Action> = self.actions.iter().filter(|a| in_scope(a)).collect();
        actions.sort_by_key(|a| a.scope == "everywhere");
        if let Some(a) = actions.iter().find(|a| self.bindings(&a.id).iter().any(|b| b.0.len() == 1 && b.0[0].pressed_by(mods, key))) {
            return Press::Action(a.id.clone());
        }
        if let Some(first) = actions.iter().flat_map(|a| self.bindings(&a.id)).find(|b| b.0.len() == 2 && b.0[0].pressed_by(mods, key)).map(|b| b.0[0]) {
            self.pending = Some((first, now));
            return Press::Chord;
        }
        Press::None
    }

    /// The keys pressed this frame (`mods` held), before anything asks for them: a chord waiting ends at a key that's
    /// none of its second keys, which then counts as itself (Ctrl+K, then x, then Ctrl+0 still folded everything).
    pub(crate) fn keys_came(&mut self, mods: Modifiers, keys: &[Key]) {
        let Some((first, _)) = self.pending else { return };
        if keys.is_empty() {
            return;
        }
        let second = keys.iter().any(|k| self.actions.iter().any(|a| self.bindings(&a.id).iter().any(|b| b.0.len() == 2 && b.0[0] == first && b.0[1].pressed_by(mods, *k))));
        if !second {
            self.pending = None;
        }
    }

    /// Ends a chord begun (focus left, a click): the next key is a key of its own.
    pub fn cancel_chord(&mut self) {
        self.pending = None;
    }

    /// Whether a chord's first key is waiting for its second (at `now`).
    pub fn chord_waiting(&self, now: f64) -> bool {
        self.pending.is_some_and(|(_, at)| now - at <= CHORD_WAIT)
    }

    /// Whether `id` is pressed by `key` with `mods` at `now`, given this frame's chord state: true for its key, or a
    /// chord's second key when its first waits. A chord's first key starts it (`Some(false)`: the key is taken).
    pub(crate) fn pressed(&mut self, id: &str, mods: Modifiers, key: Key, now: f64) -> Option<bool> {
        let bindings = self.bindings(id);
        if let Some((first, at)) = self.pending
            && now - at <= CHORD_WAIT
            && bindings.iter().any(|b| b.0.len() == 2 && b.0[0] == first && b.0[1].pressed_by(mods, key))
        {
            self.pending = None;
            return Some(true);
        }
        if bindings.iter().any(|b| b.0.len() == 1 && b.0[0].pressed_by(mods, key)) {
            return Some(true);
        }
        if let Some(b) = bindings.iter().find(|b| b.0.len() == 2 && b.0[0].pressed_by(mods, key)) {
            self.pending = Some((b.0[0], now));
            return Some(false);
        }
        None
    }
}

#[cfg(test)]
mod tests {

    /// A chord waiting ends at any key that isn't one of its second keys; one of everywhere's, asked by a screen
    /// (the code editor) on its second key, is left for the app's `Ui::action`.
    #[test]
    fn a_chord_ends_at_another_key_and_everywheres_reaches_the_app() {
        let mut k = keymap();
        k.register(Action::new("closeAll", "Close All", "everywhere", &["Ctrl+K Ctrl+W"]));
        let ctrl = Modifiers::COMMAND;
        assert_eq!(k.pressed("editor.foldAll", ctrl, Key::K, 0.0), Some(false));
        k.keys_came(Modifiers::NONE, &[Key::X]);
        assert_eq!(k.pressed("editor.foldAll", ctrl, Key::Num0, 0.1), None, "x ended it");
        // Begun in the editor, the app's chord still fires
        assert_eq!(k.press(&["editor"], ctrl, Key::K, 0.0), Press::Chord);
        k.keys_came(ctrl, &[Key::W]);
        assert_eq!(k.press(&["editor"], ctrl, Key::W, 0.1), Press::Action(String::from("closeAll")));
        assert_eq!(k.pressed("closeAll", ctrl, Key::W, 0.1), Some(true), "still waiting for the app");
    }

    use super::*;

    fn keymap() -> Keymap {
        let mut k = Keymap::default();
        k.register(Action::new("save", "Save", "everywhere", &["Ctrl+S"]));
        k.register(Action::new("files.find", "Find", "files", &["Ctrl+F"]));
        k.register(Action::new("editor.foldAll", "Fold All", "editor", &["Ctrl+K Ctrl+0"]));
        k.register(Action::new("pages.find", "Find in Page", "pages", &["Ctrl+F"]));
        k
    }

    #[test]
    fn bindings_are_written_and_read_back_on_every_system() {
        let b = Binding::parse("Ctrl+Shift+F").unwrap();
        assert_eq!(b, Binding::key(Modifiers::COMMAND_SHIFT, Key::F));
        assert_eq!(b.label(false), "Ctrl+Shift+F");
        assert_eq!(b.label(true), "Cmd+Shift+F", "Command on macOS");
        assert_eq!(Binding::parse("cmd+shift+f"), Some(b), "written on a Mac, read anywhere");
        let chord = Binding::parse("Ctrl+K Ctrl+0").unwrap();
        assert_eq!(chord.to_string(), "Ctrl+K Ctrl+0");
        assert_eq!(Binding::parse("Shift+F12").unwrap().to_string(), "Shift+F12");
        assert_eq!(Binding::parse("Ctrl++").unwrap().0[0].key, Key::Plus);
        assert_eq!(Binding::parse("Alt+["), Some(Binding::key(Modifiers::ALT, Key::BracketLeft)));
        assert_eq!(Binding::parse("Hyper+F"), None);
        assert_eq!(Binding::parse("A B C"), None, "at most two chords");
    }

    /// A binding made from the modifiers held as a key was pressed is the one written with those keys. Off macOS
    /// Control is the key shortcuts use, so the modifiers held say both: kept as both, a binding set by pressing
    /// Ctrl+S was written "Control+Ctrl+S", and was never the same as Ctrl+S, so no conflict with it was found.
    #[test]
    fn a_binding_made_from_the_keys_pressed_is_the_one_written_with_them() {
        let held = Modifiers { ctrl: true, ..Modifiers::COMMAND };
        let pressed = Binding::key(held, Key::S);
        if cfg!(target_os = "macos") {
            assert_eq!(pressed.to_string(), "Control+Ctrl+S", "Control and Command are two keys there");
            return;
        }
        assert_eq!(pressed, Binding::parse("Ctrl+S").unwrap());
        assert_eq!(pressed.to_string(), "Ctrl+S");
        assert_eq!(keymap().conflicts("new", "everywhere", &pressed), ["save"]);
        assert_eq!(Binding::parse("Control+Ctrl+S"), Binding::parse("Ctrl+S"), "one saved with both reads as it");
        let mut k = keymap();
        assert_eq!(k.press(&["files"], held, Key::S, 0.0), Press::Action(String::from("save")), "and is pressed by them");
    }

    #[test]
    fn a_changed_binding_runs_its_action_and_the_old_keys_dont() {
        let mut k = keymap();
        assert_eq!(k.press(&["files"], Modifiers::COMMAND, Key::F, 0.0), Press::Action(String::from("files.find")));
        k.set("files.find", vec![Binding::parse("Ctrl+Shift+G").unwrap()]);
        assert_eq!(k.press(&["files"], Modifiers::COMMAND, Key::F, 0.0), Press::None);
        assert_eq!(k.press(&["files"], Modifiers::COMMAND_SHIFT, Key::G, 0.0), Press::Action(String::from("files.find")));
        assert_eq!(k.label("files.find").as_deref(), Some(if cfg!(target_os = "macos") { "Cmd+Shift+G" } else { "Ctrl+Shift+G" }));
        assert_eq!(k.custom()["files.find"], ["Ctrl+Shift+G"]);
        k.reset("files.find");
        assert_eq!(k.bindings("files.find"), vec![Binding::parse("Ctrl+F").unwrap()], "reset restores the default");
        k.set("files.find", vec![Binding::parse("Ctrl+F").unwrap()]);
        assert!(k.custom().is_empty(), "its default isn't a change");
    }

    #[test]
    fn chords_wait_for_their_second_key_and_any_other_ends_them() {
        let mut k = keymap();
        assert_eq!(k.press(&["editor"], Modifiers::COMMAND, Key::K, 0.0), Press::Chord);
        assert_eq!(k.press(&["editor"], Modifiers::COMMAND, Key::Num0, 0.5), Press::Action(String::from("editor.foldAll")));
        assert_eq!(k.press(&["editor"], Modifiers::COMMAND, Key::K, 1.0), Press::Chord);
        assert_eq!(k.press(&["editor"], Modifiers::COMMAND, Key::Num0, 3.0), Press::None, "too late");
        assert_eq!(k.press(&["editor"], Modifiers::COMMAND, Key::K, 4.0), Press::Chord);
        assert_eq!(k.press(&["editor"], Modifiers::COMMAND, Key::S, 4.2), Press::Action(String::from("save")), "another key counts as itself");
        assert!(!k.chord_waiting(4.3));
    }

    #[test]
    fn a_binding_used_where_the_same_keys_reach_is_a_conflict() {
        let k = keymap();
        let ctrl_f = Binding::parse("Ctrl+F").unwrap();
        assert!(k.conflicts("files.find", "files", &ctrl_f).is_empty(), "Pages' Find is elsewhere");
        assert_eq!(k.conflicts("new", "everywhere", &ctrl_f), ["files.find", "pages.find"]);
        assert_eq!(k.conflicts("new", "files", &Binding::parse("Ctrl+S").unwrap()), ["save"], "everywhere meets files");
        assert_eq!(k.conflicts("new", "editor", &Binding::parse("Ctrl+K").unwrap()), ["editor.foldAll"], "a chord's first key");
    }

    /// A screen asks for its action, and gets it by whatever keys it's bound to now; a chord's first key is taken.
    #[test]
    fn a_screen_asks_for_an_action_and_gets_it_by_its_keys_now() {
        let mut h = crate::Harness::new_state(
            |ui, found: &mut Vec<&'static str>| {
                if ui.action("files.find") {
                    found.push("find");
                }
                if ui.action("editor.foldAll") {
                    found.push("fold all");
                }
            },
            Vec::new(),
        );
        h.ctx().keymap = keymap();
        h.step();
        h.shortcut(Modifiers::COMMAND, Key::F).step();
        assert_eq!(*h.state(), ["find"]);
        h.ctx().keymap.set("files.find", vec![Binding::parse("Alt+F").unwrap()]);
        h.shortcut(Modifiers::COMMAND, Key::F).step();
        assert_eq!(*h.state(), ["find"], "the old keys do nothing");
        h.shortcut(Modifiers::ALT, Key::F).step();
        h.shortcut(Modifiers::COMMAND, Key::K).step();
        h.shortcut(Modifiers::COMMAND, Key::Num0).step();
        assert_eq!(*h.state(), ["find", "find", "fold all"]);
    }

    /// The code editor goes by the app's keymap once it has the editor's actions: a changed binding works there and
    /// the old keys don't.
    #[test]
    fn the_code_editor_goes_by_the_apps_keymap() {
        use crate::widgets::code_editor::{CodeEditor, actions};
        let mut h = crate::Harness::new_state(|ui, ed: &mut CodeEditor| { ui.code_editor(ed); }, CodeEditor::new("one\ntwo"));
        for a in actions() {
            h.ctx().keymap.register(a);
        }
        h.ctx().keymap.set("editor.selectAll", vec![Binding::parse("Alt+A").unwrap()]);
        h.step();
        h.click(crate::Role::Code, "Code").step();
        h.shortcut(Modifiers::COMMAND, Key::A).step();
        assert!(h.state().primary_selection().is_empty(), "Ctrl+A isn't Select All now");
        h.shortcut(Modifiers::ALT, Key::A).step();
        assert_eq!(h.state().text_between(h.state().primary_selection().anchor, h.state().primary_selection().head).len(), 7);
    }
}
