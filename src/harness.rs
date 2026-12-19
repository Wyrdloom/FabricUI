//! A headless test harness: an app's UI run frame by frame with no window or GPU, its widgets
//! found by role and label in the accessibility tree (every widget is in it, with nothing for
//! the app to do), and driven as a user would: clicks, typing, keys and shortcuts, scrolling
//! and dragging.
//!
//! ```
//! use fabric_ui::{Harness, Key, Role};
//!
//! let mut h = Harness::new_state(|ui, count: &mut u32| {
//!     if ui.button("Add").clicked() {
//!         *count += 1;
//!     }
//!     ui.label(&format!("{count} added"));
//! }, 0);
//! h.click(Role::Button, "Add");
//! assert_eq!(*h.state(), 1);
//! h.get(Role::Label, "1 added");
//! h.press(Key::Tab);
//! h.press(Key::Enter);
//! h.wait_for(|t| t.find(Role::Label, "2 added").is_some()).unwrap();
//! ```
//!
//! Each frame moves time on by a sixtieth of a second. Each action is followed by a frame with
//! nothing happening, so the tree shows what the action did (a scroll moves content the frame
//! after). Tests wait for what the UI shows (`wait_for`), frame by frame, never for an amount
//! of time.

use crate::access::{AccessAction, AccessNode, AccessRequest, AccessTree, Role};
use crate::context::{Context, FrameOutput};
use crate::geom::{Rect, Vec2, vec2};
use crate::input::{ButtonState, InputEvent, Key, Modifiers, UiInput};
use crate::ui::Ui;

/// Seconds a frame takes.
const FRAME: f64 = 1.0 / 60.0;
/// The most frames `wait_for` runs before giving up.
const WAIT_FRAMES: usize = 600;

/// The app a harness runs: its UI, drawn each frame with its state.
type App<'a, S> = Box<dyn FnMut(&mut Ui, &mut S) + 'a>;

/// An app's UI run headless for tests (see the module's documentation).
pub struct Harness<'a, S = ()> {
    ctx: Context,
    app: App<'a, S>,
    state: S,
    size: Vec2,
    time: f64,
    pointer: Option<Vec2>,
    modifiers: Modifiers,
    last: FrameOutput,
    /// Text copied by the UI since the test last looked (`take_copied`).
    copied: Option<String>,
    /// The primary button is held down between frames (`drag_hold`, until `release_at`).
    primary_held: bool,
}

impl<'a> Harness<'a, ()> {
    /// `app` drawn into an 800 by 600 point window, one frame run already.
    pub fn new(mut app: impl FnMut(&mut Ui) + 'a) -> Harness<'a, ()> {
        Harness::new_state(move |ui, _: &mut ()| app(ui), ())
    }
}

impl<'a, S> Harness<'a, S> {
    /// `app` drawn with `state` (which the test can read and change between frames: `state`,
    /// `state_mut`), into an 800 by 600 point window, one frame run already.
    pub fn new_state(app: impl FnMut(&mut Ui, &mut S) + 'a, state: S) -> Harness<'a, S> {
        let mut ctx = Context::new();
        // Text drawn the same on every machine
        ctx.fonts.set_system_fonts(false);
        let mut h = Harness { ctx, app: Box::new(app), state, size: vec2(800.0, 600.0), time: 0.0, pointer: None, modifiers: Modifiers::NONE, last: FrameOutput::default(), copied: None, primary_held: false };
        h.step();
        h
    }

    /// The window's size in points (a frame is run at the new size).
    pub fn set_size(&mut self, size: Vec2) -> &mut Self {
        self.size = size;
        self.step();
        self
    }

    /// The context: its theme, fonts and memory, to set up before frames.
    pub fn ctx(&mut self) -> &mut Context {
        &mut self.ctx
    }

    pub fn state(&self) -> &S {
        &self.state
    }

    pub fn state_mut(&mut self) -> &mut S {
        &mut self.state
    }

    /// The last frame's output (what was drawn, the cursor, what was copied).
    pub fn output(&self) -> &FrameOutput {
        &self.last
    }

    /// The fonts and the last frame's output together, to draw the frame (`OffscreenRenderer::render`): a
    /// recording of an app driven by a harness.
    pub fn frame_to_draw(&mut self) -> (&mut crate::text::Fonts, &FrameOutput) {
        (&mut self.ctx.fonts, &self.last)
    }

    /// The last frame's widgets.
    pub fn tree(&self) -> &AccessTree {
        &self.last.access
    }

    /// Text the UI copied (Ctrl+C) since this was last asked.
    pub fn take_copied(&mut self) -> Option<String> {
        self.copied.take()
    }

    /// Modifiers held from now on, until changed (Shift held while clicking, say).
    pub fn hold(&mut self, modifiers: Modifiers) -> &mut Self {
        self.modifiers = modifiers;
        self
    }

    /// Runs one frame of `input` (its time, and its pointer when it has none, filled in). Its
    /// modifiers are used as given: Modifiers::NONE is a frame with none held, whatever `hold`
    /// said (the helpers, `press`, `click_at` and the rest, start from what's held).
    pub fn run(&mut self, mut input: UiInput) -> &FrameOutput {
        self.time += FRAME;
        input.time = self.time;
        input.pointer = input.pointer.or(self.pointer);
        self.pointer = input.pointer;
        if self.primary_held && input.primary == ButtonState::default() {
            input.primary.down = true;
        }
        let rect = Rect::from_min_size(Vec2::ZERO, self.size);
        let (app, state) = (&mut self.app, &mut self.state);
        self.last = self.ctx.run(input, rect, |ui| app(ui, state));
        if let Some(t) = self.last.copied_text.clone() {
            self.copied = Some(t);
        }
        &self.last
    }

    /// A frame's input with nothing happening but the modifiers being held (`hold`).
    fn held(&self) -> UiInput {
        UiInput { modifiers: self.modifiers, ..Default::default() }
    }

    /// Lets `seconds` go by with no frame drawn, as an app with nothing to draw waits for input.
    pub fn pass_time(&mut self, seconds: f64) -> &mut Self {
        self.time += seconds.max(0.0);
        self
    }

    /// One frame with nothing happening.
    pub fn step(&mut self) -> &FrameOutput {
        self.run(self.held())
    }

    /// Runs `frames` frames with nothing happening (time passing, for a tooltip, say); none for
    /// 0. Returns the last frame's output.
    pub fn steps(&mut self, frames: usize) -> &FrameOutput {
        for _ in 0..frames {
            self.step();
        }
        &self.last
    }

    /// Runs frames until `done` holds for the tree, up to 600; Err with the tree when it never
    /// does.
    pub fn wait_for(&mut self, mut done: impl FnMut(&AccessTree) -> bool) -> Result<(), String> {
        for _ in 0..WAIT_FRAMES {
            if done(&self.last.access) {
                return Ok(());
            }
            self.step();
        }
        if done(&self.last.access) {
            return Ok(());
        }
        Err(format!("waited {WAIT_FRAMES} frames; the UI shows:\n{}", self.last.access.dump()))
    }

    /// Runs frames until the app's state passes `done`, up to 600.
    pub fn wait_for_state(&mut self, mut done: impl FnMut(&S) -> bool) -> Result<(), String> {
        for _ in 0..WAIT_FRAMES {
            if done(&self.state) {
                return Ok(());
            }
            self.step();
        }
        if done(&self.state) { Ok(()) } else { Err(format!("waited {WAIT_FRAMES} frames for the state")) }
    }

    // --- Finding widgets ---------------------------------------------------------------

    /// The widget with `role` and `label` in the last frame, if there is one.
    pub fn query(&self, role: Role, label: &str) -> Option<AccessNode> {
        self.last.access.find(role, label).cloned()
    }

    /// The widget with `role` and `label` in the last frame; panics showing the tree when
    /// there isn't one.
    #[track_caller]
    pub fn get(&self, role: Role, label: &str) -> AccessNode {
        self.query(role, label).unwrap_or_else(|| panic!("no {role:?} {label:?}; the UI shows:\n{}", self.last.access.dump()))
    }

    /// The widget labelled `label`, whatever its role; panics when there isn't one.
    #[track_caller]
    pub fn get_label(&self, label: &str) -> AccessNode {
        self.last.access.find_label(label).cloned().unwrap_or_else(|| panic!("nothing labelled {label:?}; the UI shows:\n{}", self.last.access.dump()))
    }

    /// Every widget with `role`.
    pub fn all(&self, role: Role) -> Vec<AccessNode> {
        self.last.access.all(role).into_iter().cloned().collect()
    }

    /// The widget with keyboard focus.
    pub fn focused(&self) -> Option<AccessNode> {
        self.last.access.focus.and_then(|f| self.last.access.get(f)).cloned()
    }

    // --- The pointer -------------------------------------------------------------------

    /// Where to point at a widget: the middle of what of it is in view, within the scroll area
    /// or clip it's drawn in. A disabled widget can be pointed at, to check that clicking it
    /// does nothing.
    #[track_caller]
    fn point_at(&self, n: &AccessNode) -> Vec2 {
        assert!(!n.offscreen, "{:?} {:?} is out of view", n.role, n.label);
        let view = Rect::from_min_size(Vec2::ZERO, self.size);
        let hit = self.ctx.memory.hit_rects.get(&n.id).copied().unwrap_or(n.rect);
        let r = hit.intersect(&view);
        assert!(r.is_positive(), "{:?} {:?} is outside the window", n.role, n.label);
        r.center()
    }

    /// Frames run while the last one said a dialog or menu is being drawn again at its new size
    /// (`FrameOutput::settling`), as a window draws them before a person can point at anything:
    /// a widget is pointed at where it settled, not where a list arriving moved it from
    /// (2026-12-09, clicks in a dialog fitted to its content missed the frame its content grew).
    fn settle(&mut self) {
        for _ in 0..crate::widgets::SETTLE {
            if !self.last.settling {
                break;
            }
            self.step();
        }
    }

    /// The pointer moved onto the widget `find` gives, and moved again while that frame drew it elsewhere (as a
    /// person aims again): where it is once the pointer's over it (2026-12-09: what loaded above a widget between the
    /// frame read and the click moved it from under the click).
    #[track_caller]
    fn aim(&mut self, find: impl Fn(&Self) -> AccessNode) -> Vec2 {
        self.settle();
        let mut p = self.point_at(&find(self));
        self.hover_at(p);
        for _ in 0..crate::widgets::SETTLE {
            let n = find(self);
            let hit = self.ctx.memory.hit_rects.get(&n.id).copied().unwrap_or(n.rect);
            if hit.contains(p) {
                break;
            }
            p = self.point_at(&n);
            self.hover_at(p);
        }
        p
    }

    /// The pointer moved to `p`.
    pub fn hover_at(&mut self, p: Vec2) -> &mut Self {
        self.run(UiInput { pointer: Some(p), ..self.held() });
        self
    }

    /// The pointer moved onto the widget with `role` and `label`.
    #[track_caller]
    pub fn hover(&mut self, role: Role, label: &str) -> &mut Self {
        self.settle();
        let p = self.point_at(&self.get(role, label));
        self.hover_at(p)
    }

    fn button_frames(&mut self, p: Vec2, secondary: bool) {
        self.hover_at(p);
        self.press_frames(p, secondary);
    }

    /// The button pressed and released at `p` (the pointer already there), a frame each, and a frame after.
    fn press_frames(&mut self, p: Vec2, secondary: bool) {
        let (down, up) = (ButtonState { down: true, pressed: true, released: false }, ButtonState { down: false, pressed: false, released: true });
        let base = self.held();
        let frame = |b: ButtonState| if secondary { UiInput { pointer: Some(p), secondary: b, ..base.clone() } } else { UiInput { pointer: Some(p), primary: b, ..base.clone() } };
        self.run(frame(down));
        self.run(frame(up));
        self.step();
    }

    /// A click at `p`: the pointer moves there, presses, and releases, a frame each.
    pub fn click_at(&mut self, p: Vec2) -> &mut Self {
        self.button_frames(p, false);
        self
    }

    /// A click on the widget with `role` and `label`.
    #[track_caller]
    pub fn click(&mut self, role: Role, label: &str) -> &mut Self {
        self.press_on(|h| h.get(role, label), |h| h.query(role, label), false);
        self
    }

    /// A click on the widget labelled `label`, whatever its role.
    #[track_caller]
    pub fn click_label(&mut self, label: &str) -> &mut Self {
        self.press_on(|h| h.get_label(label), |h| h.last.access.find_label(label).cloned(), false);
        self
    }

    /// The button pressed on the widget `find` gives and released there, a frame each, and a frame after. A press
    /// whose own frame drew the widget elsewhere (something arriving above it just then) is let go away from
    /// everything, so nothing is clicked, and the widget aimed at again, as a person clicks again; so is one let go
    /// with the widget moved from under it and nothing clicked (2026-12-19: an answer landing in the press's or the
    /// release's frame moved a button from under it, and the click was lost now and then).
    /// `found` is `find` without the panic: a widget gone once pressed (a press acted on at once) took the press.
    #[track_caller]
    fn press_on(&mut self, find: impl Fn(&Self) -> AccessNode, found: impl Fn(&Self) -> Option<AccessNode>, secondary: bool) {
        let (down, up) = (ButtonState { down: true, pressed: true, released: false }, ButtonState { down: false, pressed: false, released: true });
        let input = |h: &Self, b: ButtonState, p: Vec2| {
            let base = UiInput { pointer: Some(p), ..h.held() };
            if secondary { UiInput { secondary: b, ..base } } else { UiInput { primary: b, ..base } }
        };
        for _ in 0..crate::widgets::SETTLE {
            let p = self.aim(&find);
            self.run(input(self, down, p));
            let under = |h: &Self| found(h).is_none_or(|n| h.ctx.memory.hit_rects.get(&n.id).copied().unwrap_or(n.rect).contains(p));
            if under(self) {
                let press = self.ctx.memory.presses;
                self.run(input(self, up, p));
                // (Moved from under the pointer as it was let go, and so nothing clicked: clicked again)
                let clicked = secondary || self.ctx.memory.last_click.is_some_and(|c| c.4 == press);
                if clicked || under(self) {
                    self.step();
                    return;
                }
                continue;
            }
            // (Let go outside the window: on nothing)
            self.run(input(self, up, crate::vec2(-1.0, -1.0)));
        }
        let p = self.aim(&find);
        self.press_frames(p, secondary);
    }

    /// Two clicks on the widget in quick succession.
    #[track_caller]
    pub fn double_click(&mut self, role: Role, label: &str) -> &mut Self {
        self.settle();
        let p = self.point_at(&self.get(role, label));
        self.click_at(p);
        self.click_at(p)
    }

    /// A click with the secondary (right) button on the widget: its context menu.
    #[track_caller]
    pub fn right_click(&mut self, role: Role, label: &str) -> &mut Self {
        self.press_on(|h| h.get(role, label), |h| h.query(role, label), true);
        self
    }

    /// A click with the secondary (right) button at `p`: the context menu of what's there.
    pub fn right_click_at(&mut self, p: Vec2) -> &mut Self {
        self.button_frames(p, true);
        self
    }

    /// The wheel turned by `delta` points over `p` (positive y scrolls content up, as pushing
    /// it on a trackpad).
    pub fn scroll_at(&mut self, p: Vec2, delta: Vec2) -> &mut Self {
        self.run(UiInput { pointer: Some(p), wheel: delta, ..self.held() });
        self.step();
        self
    }

    /// The wheel turned over the widget with `role` and `label`.
    #[track_caller]
    pub fn scroll(&mut self, role: Role, label: &str, delta: Vec2) -> &mut Self {
        self.settle();
        let p = self.point_at(&self.get(role, label));
        self.scroll_at(p, delta)
    }

    /// A drag with the primary button from `from` to `to`, in `steps` moves (a frame each), then
    /// a frame releasing it.
    pub fn drag_at(&mut self, from: Vec2, to: Vec2, steps: usize) -> &mut Self {
        let down = ButtonState { down: true, pressed: false, released: false };
        self.hover_at(from);
        self.run(UiInput { pointer: Some(from), primary: ButtonState { down: true, pressed: true, released: false }, ..self.held() });
        let steps = steps.max(1);
        for k in 1..=steps {
            let t = k as f32 / steps as f32;
            self.run(UiInput { pointer: Some(from + (to - from) * t), primary: down, ..self.held() });
        }
        self.run(UiInput { pointer: Some(to), primary: ButtonState { down: false, pressed: false, released: true }, ..self.held() });
        self.step();
        self
    }

    /// A drag with the primary button from `from` to `to` (in 4 moves), still held: frames run
    /// from now on hold it down (keys can be pressed during the drag) until `release_at`.
    pub fn drag_hold(&mut self, from: Vec2, to: Vec2) -> &mut Self {
        let down = ButtonState { down: true, pressed: false, released: false };
        self.hover_at(from);
        self.run(UiInput { pointer: Some(from), primary: ButtonState { down: true, pressed: true, released: false }, ..self.held() });
        for k in 1..=4 {
            let t = k as f32 / 4.0;
            self.run(UiInput { pointer: Some(from + (to - from) * t), primary: down, ..self.held() });
        }
        self.primary_held = true;
        self.step();
        self
    }

    /// The primary button held since `drag_hold` let go of at `p` (moved there first).
    pub fn release_at(&mut self, p: Vec2) -> &mut Self {
        self.run(UiInput { pointer: Some(p), ..self.held() });
        self.primary_held = false;
        self.run(UiInput { pointer: Some(p), primary: ButtonState { down: false, pressed: false, released: true }, ..self.held() });
        self.step();
        self
    }

    // --- Popups in surfaces of their own -------------------------------------------------

    /// The popup with `id` from the last frame (with `Context::set_separate_popups`); panics when
    /// there isn't one.
    #[track_caller]
    pub fn popup(&self, id: crate::context::Id) -> crate::paint::PopupOutput {
        self.last.popups.iter().find(|p| p.id == id).cloned().unwrap_or_else(|| panic!("no popup {id:?}; there are {:?}", self.last.popups.iter().map(|p| p.id).collect::<Vec<_>>()))
    }

    /// The pointer moved onto popup `id`'s own surface, to `local` from its top left (as an app
    /// showing popups in surfaces of their own gives it: `UiInput::popup_pointer`).
    pub fn hover_popup_at(&mut self, id: crate::context::Id, local: Vec2) -> &mut Self {
        self.run(UiInput { popup_pointer: Some((id, local)), ..self.held() });
        self
    }

    /// A click on popup `id`'s own surface at `local` from its top left.
    pub fn click_popup_at(&mut self, id: crate::context::Id, local: Vec2) -> &mut Self {
        let (down, up) = (ButtonState { down: true, pressed: true, released: false }, ButtonState { down: false, pressed: false, released: true });
        self.hover_popup_at(id, local);
        self.run(UiInput { popup_pointer: Some((id, local)), primary: down, ..self.held() });
        self.run(UiInput { popup_pointer: Some((id, local)), primary: up, ..self.held() });
        self.step();
        self
    }

    /// The widget with `role` and `label` dragged by `by` points.
    #[track_caller]
    pub fn drag(&mut self, role: Role, label: &str, by: Vec2) -> &mut Self {
        self.settle();
        let p = self.point_at(&self.get(role, label));
        self.drag_at(p, p + by, 8)
    }

    // --- The keyboard ------------------------------------------------------------------

    /// A frame with `events`, with `modifiers` held, and then a frame for each of them the
    /// context held for later (it takes a key a frame: `Context::begin_frame`).
    pub fn events(&mut self, events: Vec<InputEvent>, modifiers: Modifiers) -> &mut Self {
        self.run(UiInput { events, modifiers, ..Default::default() });
        self.drain();
        self.step();
        self
    }

    /// Frames with nothing new happening until no events are held for later.
    fn drain(&mut self) {
        while self.ctx.has_held_input() {
            self.step();
        }
    }

    /// `key` pressed, with the modifiers being held (`hold`).
    pub fn press(&mut self, key: Key) -> &mut Self {
        let m = self.modifiers;
        self.events(vec![InputEvent::Key(key)], m)
    }

    /// `key` pressed with `modifiers` (a shortcut: `shortcut(Modifiers::COMMAND, Key::S)`).
    pub fn shortcut(&mut self, modifiers: Modifiers, key: Key) -> &mut Self {
        self.events(vec![InputEvent::Key(key)], modifiers)
    }

    /// `text` typed into whatever has focus, a character a frame as a keyboard sends it.
    pub fn type_text(&mut self, text: &str) -> &mut Self {
        for c in text.chars() {
            let mut events = Vec::new();
            if let Some(k) = Key::from_char(c) {
                events.push(InputEvent::Key(k));
            }
            if c == '\n' {
                events.push(InputEvent::Key(Key::Enter));
            } else {
                events.push(InputEvent::Text(c.to_string()));
            }
            let m = Modifiers { shift: c.is_uppercase(), ..self.modifiers };
            self.events(events, m);
        }
        self
    }

    /// `text` pasted into whatever has focus.
    pub fn paste(&mut self, text: &str) -> &mut Self {
        let m = self.modifiers;
        self.events(vec![InputEvent::Paste(text.to_string())], m)
    }

    /// `files` dragged in from another app and let go at `at` (None: the window system didn't
    /// say where).
    pub fn drop_files(&mut self, files: &[std::path::PathBuf], at: Option<Vec2>) -> &mut Self {
        let m = self.modifiers;
        self.events(vec![InputEvent::Dropped { files: files.to_vec(), at }], m)
    }

    /// A screen reader's request to the widget with `role` and `label`.
    #[track_caller]
    pub fn request(&mut self, role: Role, label: &str, action: AccessAction) -> &mut Self {
        let target = self.get(role, label).id;
        let m = self.modifiers;
        self.events(vec![InputEvent::Access(AccessRequest { target, action })], m)
    }

    /// Keyboard focus moved to the widget with `role` and `label` (as a screen reader moves it).
    #[track_caller]
    pub fn focus(&mut self, role: Role, label: &str) -> &mut Self {
        self.request(role, label, AccessAction::Focus);
        self.step();
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A widget moved by what arrives above it as the pointer goes to it is aimed at again, where that frame drew
    /// it, as a person would (2026-12-09: a status line arriving moved a button from under the click, which missed).
    #[test]
    fn a_widget_moved_as_the_pointer_goes_to_it_is_aimed_at_again() {
        // (frames drawn, the frame the rows above it arrive, presses)
        let mut h = Harness::new_state(
            |ui, s: &mut (u32, u32, u32)| {
                s.0 += 1;
                if s.1 > 0 && s.0 >= s.1 {
                    for i in 0..6 {
                        ui.label(&format!("Arrived {i}"));
                    }
                }
                if ui.button("Save").clicked() {
                    s.2 += 1;
                }
            },
            (0, 0, 0),
        );
        h.step();
        // (They arrive in the frame the pointer moves there)
        let next = h.state().0 + 1;
        h.state_mut().1 = next;
        h.click(Role::Button, "Save");
        assert!(h.query(Role::Label, "Arrived 0").is_some(), "the rows arrived");
        assert_eq!(h.state().2, 1);
    }

    /// A widget moved by what arrives above it in the very frame it's pressed is clicked again where it is, and
    /// nothing drawn where it was is clicked (2026-12-19: an answer landing in the press's frame lost the click).
    #[test]
    fn a_widget_moved_in_the_frame_its_pressed_is_clicked_where_it_went() {
        // (rows arrived, Save's clicks, what took the press where Save was)
        let mut h = Harness::new_state(
            |ui, s: &mut (bool, u32, u32)| {
                // (They arrive in the first frame the button is held)
                s.0 |= ui.primary_down();
                if s.0 {
                    if ui.button("Arrived").clicked() {
                        s.2 += 1;
                    }
                    ui.label("Arrived too");
                }
                if ui.button("Save").clicked() {
                    s.1 += 1;
                }
            },
            (false, 0, 0),
        );
        h.step();
        h.click(Role::Button, "Save");
        assert!(h.state().0, "the rows arrived as it was pressed");
        assert_eq!((h.state().1, h.state().2), (1, 0), "Save clicked once, and nothing in its place");
    }

    /// A widget moved by what arrives above it in the frame it's let go is clicked again where it went.
    #[test]
    fn a_widget_moved_in_the_frame_its_let_go_is_clicked_where_it_went() {
        // (frames the button was held, rows arrived, Save's clicks)
        let mut h = Harness::new_state(
            |ui, s: &mut (u32, bool, u32)| {
                // (They arrive in the first frame after one with the button held)
                if s.0 > 0 {
                    s.1 = true;
                }
                if ui.primary_down() {
                    s.0 += 1;
                }
                if s.1 {
                    ui.label("Arrived");
                    ui.label("Arrived too");
                }
                // (Its id its own, as an app's row of buttons has, so only its place changes)
                if ui.push_id("save", |ui| ui.button("Save")).clicked() {
                    s.2 += 1;
                }
            },
            (0, false, 0),
        );
        h.step();
        h.click(Role::Button, "Save");
        assert!(h.state().1, "the rows arrived as it was let go");
        assert_eq!(h.state().2, 1, "Save clicked once");
    }

    #[test]
    fn a_disabled_widget_can_be_clicked_to_show_nothing_happens() {
        let mut h = Harness::new_state(
            |ui, n: &mut u32| {
                if ui.add_enabled(false, |ui| ui.button("Save")).clicked() {
                    *n += 1;
                }
            },
            0,
        );
        assert!(h.get(Role::Button, "Save").disabled);
        h.click(Role::Button, "Save");
        assert_eq!(*h.state(), 0);
    }

    #[test]
    fn a_widget_half_out_of_its_scroll_area_is_clicked_on_its_part_in_view() {
        let mut h = Harness::new_state(
            |ui, n: &mut u32| {
                ui.scroll_area("s", 100.0, |ui| {
                    ui.add_space(88.0);
                    if ui.button("Half").clicked() {
                        *n += 1;
                    }
                    ui.add_space(200.0);
                });
                ui.label("Below");
            },
            0,
        );
        let b = h.get(Role::Button, "Half");
        let view = h.get(Role::ScrollView, "");
        assert!(!view.rect.contains(b.rect.center()), "its middle is out of view");
        h.click(Role::Button, "Half");
        assert_eq!(*h.state(), 1);
    }

    #[test]
    fn widgets_are_found_clicked_and_waited_for() {
        let mut h = Harness::new_state(
            |ui, s: &mut (u32, bool)| {
                if ui.button("Add").clicked() {
                    s.0 += 1;
                }
                ui.checkbox(&mut s.1, "Shadows");
                ui.label(&format!("{} added", s.0));
            },
            (0, false),
        );
        h.click(Role::Button, "Add");
        assert_eq!(h.state().0, 1);
        h.click(Role::CheckBox, "Shadows");
        assert!(h.state().1);
        h.get(Role::Label, "1 added");
        assert!(h.query(Role::Label, "9 added").is_none());
        assert!(h.wait_for(|t| t.find(Role::Label, "9 added").is_some()).is_err(), "it never shows");
        h.state_mut().0 = 9;
        h.wait_for(|t| t.find(Role::Label, "9 added").is_some()).unwrap();
    }

    #[test]
    fn typing_shortcuts_and_the_keyboard_reach_the_focused_widget() {
        let mut h = Harness::new_state(
            |ui, s: &mut (String, u32)| {
                ui.text_edit(&mut s.0, "Name");
                if ui.button("Save").clicked() {
                    s.1 += 1;
                }
                if ui.shortcut(Modifiers::COMMAND, Key::S) {
                    s.1 += 10;
                }
            },
            (String::new(), 0),
        );
        h.click(Role::TextInput, "Name");
        h.type_text("Ada Lovelace");
        assert_eq!(h.state().0, "Ada Lovelace");
        h.shortcut(Modifiers::COMMAND, Key::Z);
        assert_eq!(h.state().0, "Ada ", "undone a word");
        h.press(Key::Tab);
        assert_eq!(h.focused().map(|n| n.label), Some("Save".into()));
        h.press(Key::Enter);
        h.shortcut(Modifiers::COMMAND, Key::S);
        assert_eq!(h.state().1, 11);
        h.focus(Role::TextInput, "Name");
        h.shortcut(Modifiers::COMMAND, Key::A).shortcut(Modifiers::COMMAND, Key::C);
        assert_eq!(h.take_copied().as_deref(), Some("Ada "));
    }

    #[test]
    fn scrolling_and_dragging() {
        let mut h = Harness::new_state(
            |ui, v: &mut f32| {
                ui.slider(v, 0.0..=100.0, "Strength");
                ui.scroll_area("list", 100.0, |ui| {
                    for i in 0..40 {
                        ui.label(&format!("Row {i}"));
                    }
                });
            },
            0.0,
        );
        assert!(h.get(Role::Label, "Row 30").offscreen);
        let list = h.all(Role::ScrollView)[0].rect;
        h.scroll_at(list.center(), vec2(0.0, -2000.0));
        assert!(!h.get(Role::Label, "Row 39").offscreen, "scrolled to the end");
        h.drag(Role::Slider, "Strength", vec2(60.0, 0.0));
        assert!(*h.state() > 10.0, "{}", h.state());
    }

    #[test]
    fn a_missing_widget_says_what_is_there() {
        let h = Harness::new(|ui| {
            ui.button("Save");
        });
        let err = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| h.get(Role::Button, "Load"))).unwrap_err();
        let msg = err.downcast_ref::<String>().unwrap();
        assert!(msg.contains("Button \"Save\""), "{msg}");
    }

    #[test]
    fn keys_sent_with_no_modifiers_stay_unmodified_while_one_is_held() {
        let mut h = Harness::new(|ui| {
            ui.button("One");
            ui.button("Two");
            ui.button("Three");
        });
        h.press(Key::Tab);
        assert_eq!(h.focused().map(|n| n.label), Some("One".into()));
        // Shift held, but a plain Tab sent as it is moves on, not back
        h.hold(Modifiers::SHIFT);
        h.events(vec![InputEvent::Key(Key::Tab)], Modifiers::NONE);
        assert_eq!(h.focused().map(|n| n.label), Some("Two".into()));
        h.shortcut(Modifiers::NONE, Key::Tab);
        assert_eq!(h.focused().map(|n| n.label), Some("Three".into()));
        // A key pressed with `press` is pressed with what's held
        h.press(Key::Tab);
        assert_eq!(h.focused().map(|n| n.label), Some("Two".into()));
    }

    #[test]
    fn steps_runs_exactly_the_frames_asked_for() {
        let mut h = Harness::new_state(|_, frames: &mut u32| *frames += 1, 0);
        assert_eq!(*h.state(), 1, "one frame on making it");
        h.steps(0);
        assert_eq!(*h.state(), 1);
        h.steps(3);
        assert_eq!(*h.state(), 4);
    }
}
