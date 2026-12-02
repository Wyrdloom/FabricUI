//! The `Context`: theme, fonts, input and the state widgets keep between frames.

use crate::geom::{Rect, Vec2};
use crate::input::UiInput;
use crate::paint::{DrawCmd, Painter, Quad};
use crate::text::Fonts;
use crate::theme::Theme;
use crate::ui::Ui;
use std::any::Any;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};

/// Identifies a widget across frames. Built from the parent's id and a source (a label, an
/// index, or the widget's position among its siblings).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Id(pub u64);

impl Id {
    pub fn new(source: impl Hash) -> Id {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        source.hash(&mut h);
        Id(h.finish())
    }
    pub fn with(self, source: impl Hash) -> Id {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.0.hash(&mut h);
        source.hash(&mut h);
        Id(h.finish())
    }
}

/// Mouse cursor shape the app should show.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum CursorIcon {
    #[default]
    Default,
    PointingHand,
    Text,
    ResizeHorizontal,
    ResizeVertical,
    /// Resizing by a corner: top left to bottom right, and top right to bottom left.
    ResizeNwSe,
    ResizeNeSw,
    Grab,
    Grabbing,
}

/// A finished frame: what to draw, and what the app should know.
#[derive(Clone, Debug, Default)]
pub struct FrameOutput {
    pub quads: Vec<Quad>,
    pub cmds: Vec<DrawCmd>,
    /// Text the user copied or cut this frame, for the app to put on the clipboard.
    pub copied_text: Option<String>,
    /// A widget is over the pointer or being dragged: the app shouldn't use the mouse itself.
    pub wants_pointer: bool,
    /// A text field has focus: the app shouldn't use keys itself.
    pub wants_keyboard: bool,
    pub cursor: CursorIcon,
    /// Something is animating (caret blink, a pending tooltip): draw another frame soon.
    pub needs_repaint: bool,
}

#[derive(Default)]
pub(crate) struct Memory {
    /// Frames begun so far.
    pub frame: u64,
    pub active: Option<Id>,
    pub focus: Option<Id>,
    /// A widget took focus this frame (clicks elsewhere clear it).
    pub focus_claimed: bool,
    pub data: HashMap<Id, Box<dyn Any + Send>>,
    /// The open popup (a dropdown) and where it was drawn last frame.
    pub open_popup: Option<Id>,
    pub popup_rects_prev: Vec<Rect>,
    pub popup_rects: Vec<Rect>,
    /// Widget under the pointer and since when (for tooltips).
    pub hovered: Option<Id>,
    pub hovered_since: f64,
    pub hovered_this_frame: Option<Id>,
    /// Last click: widget and time (for double clicks).
    pub last_click: Option<(Id, f64)>,
    pub drag_origin: Vec2,
    /// The active widget is held with the secondary button.
    pub active_secondary: bool,
}

pub struct Context {
    pub theme: Theme,
    pub fonts: Fonts,
    pub(crate) input: UiInput,
    pub(crate) memory: Memory,
    pub(crate) painter: Painter,
    pub(crate) prev_pointer: Option<Vec2>,
    pub(crate) output: FrameOutput,
    pixels_per_point: f32,
}

impl Default for Context {
    fn default() -> Self {
        Context::new()
    }
}

impl Context {
    pub fn new() -> Context {
        Context {
            theme: Theme::default(),
            fonts: Fonts::new(),
            input: UiInput::default(),
            memory: Memory::default(),
            painter: Painter::default(),
            prev_pointer: None,
            output: FrameOutput::default(),
            pixels_per_point: 1.0,
        }
    }

    pub fn pixels_per_point(&self) -> f32 {
        self.pixels_per_point
    }

    /// Screen pixels per UI point (the window's scale factor).
    pub fn set_pixels_per_point(&mut self, ppp: f32) {
        self.pixels_per_point = ppp.max(0.1);
        self.fonts.set_pixels_per_point(self.pixels_per_point);
    }

    /// Starts a frame with this frame's input.
    pub fn begin_frame(&mut self, input: UiInput) {
        self.memory.frame += 1;
        self.input = input;
        self.output = FrameOutput::default();
        self.memory.focus_claimed = false;
        self.memory.hovered_this_frame = None;
        self.memory.popup_rects_prev = std::mem::take(&mut self.memory.popup_rects);
        let held = if self.memory.active_secondary { self.input.secondary } else { self.input.primary };
        if self.memory.active.is_some() && !held.down && !held.released {
            // The button went up outside any frame we saw
            self.memory.active = None;
        }
    }

    /// A UI filling `rect` (in points). Call as many times as you have panels.
    pub fn ui(&mut self, rect: Rect, id_source: impl Hash) -> Ui<'_> {
        Ui::root(self, rect, Id::new(id_source))
    }

    /// Ends the frame: what to draw and what the app should know.
    pub fn end_frame(&mut self) -> FrameOutput {
        let input = &self.input;
        // A click that no widget took clears focus and closes popups
        if input.primary.pressed && !self.memory.focus_claimed {
            self.memory.focus = None;
        }
        let held = if self.memory.active_secondary { input.secondary } else { input.primary };
        if held.released {
            self.memory.active = None;
        }
        if self.memory.hovered_this_frame != self.memory.hovered {
            self.memory.hovered = self.memory.hovered_this_frame;
            self.memory.hovered_since = input.time;
        }
        if self.memory.hovered.is_some() {
            self.output.needs_repaint = true;
        }
        self.output.wants_keyboard |= self.memory.focus.is_some();
        self.output.wants_pointer |= self.memory.active.is_some();
        self.prev_pointer = input.pointer;
        let (quads, cmds) = self.painter.finish();
        let mut out = std::mem::take(&mut self.output);
        out.quads = quads;
        out.cmds = cmds;
        out
    }

    /// Runs one frame with a single UI filling `rect`.
    pub fn run(&mut self, input: UiInput, rect: Rect, f: impl FnOnce(&mut Ui)) -> FrameOutput {
        self.begin_frame(input);
        {
            let mut ui = self.ui(rect, "root");
            f(&mut ui);
        }
        self.end_frame()
    }

    /// Persistent state for widget `id` (created with `Default` the first time).
    pub(crate) fn state<T: Default + Send + 'static>(&mut self, id: Id) -> &mut T {
        let entry = self.memory.data.entry(id).or_insert_with(|| Box::new(T::default()));
        if !entry.is::<T>() {
            *entry = Box::new(T::default());
        }
        entry.downcast_mut::<T>().unwrap()
    }

    pub fn input(&self) -> &UiInput {
        &self.input
    }

    /// Whether `id` has keyboard focus.
    pub fn has_focus(&self, id: Id) -> bool {
        self.memory.focus == Some(id)
    }
    pub fn request_focus(&mut self, id: Id) {
        self.memory.focus = Some(id);
        self.memory.focus_claimed = true;
    }
    pub fn surrender_focus(&mut self, id: Id) {
        if self.memory.focus == Some(id) {
            self.memory.focus = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::vec2;
    use crate::testing::Driver;

    #[test]
    fn ids_are_the_same_from_the_same_source_and_differ_otherwise() {
        assert_eq!(Id::new("a"), Id::new("a"));
        assert_ne!(Id::new("a"), Id::new("b"));
        assert_ne!(Id::new("a").with(1), Id::new("a").with(2));
        assert_eq!(Id::new("a").with(1), Id::new("a").with(1));
    }

    #[test]
    fn widget_state_is_kept_between_frames_until_its_type_changes() {
        let mut ctx = Context::new();
        let id = Id::new("state");
        *ctx.state::<u32>(id) = 7;
        assert_eq!(*ctx.state::<u32>(id), 7);
        assert_eq!(*ctx.state::<String>(id), "", "another type starts afresh");
    }

    #[test]
    fn focus_is_taken_and_given_up_and_a_click_on_nothing_clears_it() {
        let mut d = Driver::new();
        let mut text = String::new();
        let field = d.idle(|ui| ui.text_edit(&mut text, "Name"));
        d.click(field.rect.center(), |ui| ui.text_edit(&mut text, "Name"));
        assert!(d.ctx.has_focus(field.id));
        let (_, out) = d.frame(Default::default(), |ui| ui.text_edit(&mut text, "Name"));
        assert!(out.wants_keyboard, "keys are the field's");
        d.click(vec2(290.0, 290.0), |ui| ui.text_edit(&mut text, "Name"));
        assert!(!d.ctx.has_focus(field.id));
        d.ctx.request_focus(field.id);
        assert!(d.ctx.has_focus(field.id));
        d.ctx.surrender_focus(field.id);
        assert!(!d.ctx.has_focus(field.id));
    }

    #[test]
    fn a_frame_says_when_the_pointer_is_over_a_widget_and_to_draw_again() {
        let mut d = Driver::new();
        let r = d.idle(|ui| ui.button("Save"));
        let (_, away) = d.frame(Default::default(), |ui| ui.button("Save"));
        assert!(!away.needs_repaint);
        d.hover(r.rect.center(), |ui| ui.button("Save"));
        let (_, over) = d.frame(Default::default(), |ui| ui.button("Save"));
        assert!(over.needs_repaint, "a tooltip may be waiting");
        assert_eq!(over.cursor, CursorIcon::PointingHand, "a button shows it can be clicked");
        assert!(!over.quads.is_empty() && !over.cmds.is_empty());
    }

    #[test]
    fn pixels_per_point_has_a_floor() {
        let mut ctx = Context::new();
        ctx.set_pixels_per_point(2.0);
        assert_eq!(ctx.pixels_per_point(), 2.0);
        ctx.set_pixels_per_point(0.0);
        assert!(ctx.pixels_per_point() >= 0.1);
    }
}
