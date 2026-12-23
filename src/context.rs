//! The `Context`: theme, fonts, input and the state widgets keep between frames.

use crate::access::{AccessAction, AccessTree};
use crate::geom::{Rect, Vec2};
use crate::input::{InputEvent, Key, Modifiers, UiInput};
use crate::paint::{DrawCmd, LayerId, Painter, PopupOutput, Quad};
use crate::text::Fonts;
use crate::theme::Theme;
use crate::ui::Ui;
use std::any::Any;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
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

/// Pixels an app gave the context to draw (`Context::load_image`): RGBA, 8 bits a channel, not
/// premultiplied, rows top to bottom.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageData {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// The images an app loaded and hasn't freed, by their textures' ids (`FrameOutput::images`).
pub type LoadedImages = Arc<BTreeMap<u32, Arc<ImageData>>>;

/// The first id of an image the context loads: ids below it are a renderer's own
/// (`UiRenderer::register_texture`), so the two never meet.
pub const LOADED_IMAGE_IDS: u32 = 0x8000_0000;

/// A finished frame: what to draw, and what the app should know.
#[derive(Clone, Debug, Default)]
pub struct FrameOutput {
    pub quads: Vec<Quad>,
    pub cmds: Vec<DrawCmd>,
    /// Text the user copied or cut this frame, for the app to put on the clipboard.
    pub copied_text: Option<String>,
    /// A link the user opened this frame (clicked, or Enter on it), for the app to open (in the
    /// browser, say). Each rich label also says so in its `RichResponse`. Markdown's links are
    /// checked before they're links (`MarkdownLinks`); links the app makes itself aren't.
    pub open_url: Option<String>,
    /// Files dragged past the window's edge this frame (`Ui::drag_files_out`), the button still
    /// held, for the app to go on dragging with the system's drag and drop, so another app can
    /// take them: Fabric GTK's area does; with winit, `winit_drag::drag_files`.
    pub files_dragged_out: Vec<std::path::PathBuf>,
    /// A widget is over the pointer or being dragged: the app shouldn't use the mouse itself.
    pub wants_pointer: bool,
    /// A text field has focus: the app shouldn't use keys itself.
    pub wants_keyboard: bool,
    /// The focused widget took this frame's paste shortcut as a key for itself (a terminal's
    /// plain Ctrl+V, which programs read as a key): the clipboard isn't pasted after it.
    pub paste_is_key: bool,
    pub cursor: CursorIcon,
    /// Something is animating (caret blink, a pending tooltip): draw another frame soon.
    pub needs_repaint: bool,
    /// A dialog or menu changed size this frame and is drawn again at once, placed by its new
    /// size: what this frame placed in it may be a frame out of place (`dialog::settle`).
    pub settling: bool,
    /// Draw another frame this many seconds after this one (by `UiInput::time`), even with
    /// nothing happening: glyphs or icons the atlas had no room for are tried again then
    /// (`Fonts::retry_wait`). `repaint_delay` gives it as a `Duration` to wait for.
    pub repaint_after: Option<f64>,
    /// Every widget drawn this frame, for a screen reader (see `AccessTree`, and the
    /// `accesskit` feature) and for tests.
    pub access: AccessTree,
    /// A text field has focus and takes input method (IME) text: where its caret is, for the
    /// app to place the input method's candidate window by (winit's `set_ime_cursor_area`).
    /// None: turn the input method off.
    pub ime: Option<ImeOutput>,
    /// With `Context::set_separate_popups`, every popup open this frame (menus, dropdowns,
    /// tooltips, dialogs, toasts, a dragged thing), bottom to top, each drawn on its own for the
    /// app to show in a surface of its own; `quads` and `cmds` then hold none of them. Empty
    /// otherwise: popups are drawn in `quads` above everything else.
    pub popups: Vec<PopupOutput>,
    /// With `Context::tab_wraps` off, Tab went past the last widget (or Shift+Tab past the
    /// first) this frame: focus is dropped, for the host to move it on to what's beside the UI.
    pub tab_out: Option<TabOut>,
    /// Every image loaded with `Context::load_image` and not freed: a renderer uploads those it
    /// hasn't yet as it prepares the frame, and drops those gone.
    pub images: LoadedImages,
}

impl FrameOutput {
    /// How long to wait before drawing the next frame when nothing happens (`repaint_after`),
    /// rounded up to a whole millisecond so the frame drawn then is never early. None: wait for
    /// input (or draw at once, with `needs_repaint`).
    pub fn repaint_delay(&self) -> Option<std::time::Duration> {
        let s = self.repaint_after.filter(|s| !s.is_nan())?.clamp(0.0, 86_400.0);
        Some(std::time::Duration::from_millis((s * 1000.0).ceil() as u64))
    }
}

/// Which way Tab left the UI (`FrameOutput::tab_out`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum TabOut {
    /// Tab, past the last widget.
    Forward,
    /// Shift+Tab, past the first.
    Backward,
}

/// Where the focused text field's caret is, in points, for the input method's window.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ImeOutput {
    pub rect: Rect,
}

/// Where the focused widget was drawn this frame (`Memory::focus_drawn`), moved with the scroll
/// areas round it that scroll after drawing it (`Ui::focus_scrolled`).
#[derive(Copy, Clone, Debug, PartialEq)]
pub(crate) struct FocusDrawn {
    pub id: Id,
    /// Its rect (once a scroll area round it moved it, what was in sight of it in that area).
    pub rect: Rect,
    /// What can be seen of the UI it's in (once a scroll area moved it, that area's).
    pub clip: Rect,
    /// It had a size (one with none is never out of view).
    pub sized: bool,
}

impl FocusDrawn {
    /// Whether some of it is in view.
    pub fn in_sight(&self) -> bool {
        !self.sized || self.rect.intersect(&self.clip).is_positive()
    }
}

#[derive(Default)]
pub(crate) struct Memory {
    /// Frames begun so far.
    pub frame: u64,
    pub active: Option<Id>,
    /// Where the active widget was when pressed: a widget drawn just there in a later frame under another id is the same
    /// one, its id moved by something drawn before it (a picture or a line that came in between press and release).
    pub active_rect: Rect,
    /// The active widget was drawn this frame under its own id (so no other takes its press).
    pub active_seen: bool,
    pub focus: Option<Id>,
    /// What had focus as this frame's widgets began to be drawn (a field given Escape gives up
    /// focus and leaves the key to the dialog it was in).
    pub focus_start: Option<Id>,
    /// A widget took focus this frame (clicks elsewhere clear it).
    pub focus_claimed: bool,
    /// Bumped each time focus is seen to have moved (`focus_generation`): a widget focused when
    /// it last saw one number, and focused again at another, lost focus and had it back
    /// meanwhile (a click elsewhere, then back on it, before it was drawn again).
    pub focus_gen: u64,
    /// What had focus when `focus_gen` was last brought up to date.
    pub focus_gen_of: Option<Id>,
    pub data: HashMap<Id, Box<dyn Any + Send>>,
    /// The frame each entry of `data` was last used in: state for widgets not drawn for
    /// `forget_after` frames is dropped, except the kinds kept until the app ends
    /// (`crate::widgets::kept_state`).
    pub data_seen: HashMap<Id, u64>,
    /// 0: `FORGET_AFTER`.
    pub forget_after: u64,
    /// The open popup (a dropdown) and where it was drawn last frame.
    pub open_popup: Option<Id>,
    /// Every popup drawn this frame and last (by id, bottom to top): what's under one doesn't
    /// see the pointer over it.
    pub popup_rects_prev: Vec<(Id, Rect)>,
    pub popup_rects: Vec<(Id, Rect)>,
    /// Popups that keep the pointer only from parts of their rect (toasts, with gaps between
    /// them), this frame and last: those parts. What's under the rest sees the pointer.
    pub popup_hits_prev: HashMap<Id, Vec<Rect>>,
    pub popup_hits: HashMap<Id, Vec<Rect>>,
    /// The pointer is over this popup's own surface this frame (`UiInput::popup_pointer`): only
    /// its widgets see it.
    pub pointer_popup: Option<Id>,
    /// The window's area this frame: every root UI's rect (where dialogs center and toasts go).
    pub screen_rect: Rect,
    /// Last frame's (`screen_rect` as it ended): the whole window, before this frame's root UIs
    /// are all begun.
    pub screen_rect_prev: Rect,
    /// Widget under the pointer and since when (for tooltips).
    pub hovered: Option<Id>,
    pub hovered_since: f64,
    pub hovered_this_frame: Option<Id>,
    /// The widget a press where the pointer is goes to, this frame (`Context::pointer_target`).
    pub pointer_target: Option<Id>,
    /// Last click: widget, time, where it was pressed, how many in a row it made (for double
    /// and triple clicks), and its press's number (`presses`).
    pub last_click: Option<(Id, f64, Vec2, u8, u64)>,
    /// Presses of either button before this frame: this frame's is number `presses`. Clicks
    /// count as a double or triple only from the press right before (as GDK and Windows count
    /// them): a secondary press, a primary one on nothing or let go elsewhere, or another
    /// button's (`UiInput::other_presses`) between them starts the count again.
    pub presses: u64,
    /// The active widget's press's number (`presses`).
    pub press_number: u64,
    pub drag_origin: Vec2,
    /// When the active widget was pressed (`UiInput::click_time` of the press's frame): clicks
    /// are counted from press to press, however the press and release fell into frames.
    pub press_time: f64,
    /// The active widget is held with the secondary button.
    pub active_secondary: bool,
    /// The active widget was dragged away (`drag_source`): letting go over it isn't a click,
    /// even when the drag was cancelled.
    pub active_dragged: bool,
    /// Widgets in the Tab order this frame, in order, each with the focus scope it's in (a
    /// modal dialog's, or None).
    pub focus_order: Vec<(Id, Option<Id>)>,
    pub focusable_now: HashSet<Id>,
    /// Widgets that respond to a click this frame, Tab stops or not (a tab bar's tabs, a list's
    /// rows): a screen reader may click them (`AccessNode::clickable`).
    pub clickable_now: HashSet<Id>,
    /// Widgets in the Tab order this frame that are out of view where no scroll area can bring
    /// them into view: Tab passes over them.
    pub hidden_stops: HashSet<Id>,
    /// Focus just came from Tab or a screen reader: the focused widget is scrolled into view
    /// when next drawn.
    pub reveal_focus: bool,
    /// The focused widget, when it was in view as last drawn, where the scroll areas round it
    /// left it (None: it wasn't, or wasn't drawn last frame): a scrolling dialog whose content
    /// changes keeps it in view, but doesn't pull it back into view once scrolled out of it on
    /// purpose. Set at the frame's end from `focus_drawn`.
    pub focus_in_sight: Option<Id>,
    /// Where the focused widget was drawn this frame, moved with the scroll areas round it that
    /// scrolled after drawing it (the wheel, the scrollbar, a scroll request).
    pub focus_drawn: Option<FocusDrawn>,
    /// Enabled widgets that take the pointer or keys this frame, and last: what a screen reader
    /// may move focus to.
    pub focus_targets: HashSet<Id>,
    pub focus_targets_prev: HashSet<Id>,
    /// The focus scope each widget drawn in one was in, this frame and last: a screen reader's
    /// requests reach only widgets in an open modal dialog's.
    pub scopes: HashMap<Id, Id>,
    pub scopes_prev: HashMap<Id, Id>,
    /// Widgets drawn this frame and last in a popup put over everything (toasts): a screen
    /// reader's requests reach them while a modal dialog is open, as the pointer does.
    pub on_top: HashSet<Id>,
    pub on_top_prev: HashSet<Id>,
    /// What of each widget the pointer can reach this frame (its rect within its clip), for the
    /// test harness to point at.
    pub hit_rects: HashMap<Id, Rect>,
    /// Focus came from the keyboard (Tab, a screen reader): its ring is drawn.
    pub focus_visible: bool,
    /// Frames in a row the focused widget hasn't been drawn in: after two, focus is dropped (a
    /// widget focused this frame may only be drawn next frame).
    pub focus_unseen: u8,
    /// Where the focused widget was drawn this frame (for its ring): rect, clip, layer, and the
    /// painter's popup area it's in.
    pub focus_ring: Option<(Rect, Rect, LayerId, Option<usize>)>,
    /// Widgets drawn this frame in a scroll area that can scroll them into view, and the one a
    /// screen reader asked to see (`AccessAction::ScrollIntoView`): scrolled to when next drawn.
    pub revealable: HashSet<Id>,
    pub reveal_asked: Option<Id>,
    /// A modal dialog's focus scope, this frame and last: Tab stays within it.
    pub modal_scope: Option<Id>,
    pub modal_scope_prev: Option<Id>,
    /// Between `begin_frame` and `end_frame`: this frame's popups are still being listed.
    pub in_frame: bool,
    /// This frame came with input (a key, text, a press or release, a screen reader's request).
    pub had_input: bool,
    /// This frame came with a screen reader's request (see `end_frame`).
    pub had_access: bool,
}

/// Frames a widget's state is kept for while it isn't drawn (about a minute at 60 frames a
/// second, longer when frames are drawn only on input).
const FORGET_AFTER: u64 = 3600;

/// A pointer position made sane: None (no pointer) when it isn't a number.
fn sane_point(p: Vec2) -> Option<Vec2> {
    (p.x.is_finite() && p.y.is_finite()).then_some(p)
}

impl Memory {
    /// The focus generation (`focus_gen`), bumped first if focus moved since it was last seen.
    pub(crate) fn focus_generation(&mut self) -> u64 {
        if self.focus != self.focus_gen_of {
            self.focus_gen += 1;
            self.focus_gen_of = self.focus;
        }
        self.focus_gen
    }

    /// Moves focus to `to`, the focus generation first seeing where it was, so a move away and
    /// back before anything checks still moves it on. Focus is only ever moved through this.
    pub(crate) fn set_focus(&mut self, to: Option<Id>) {
        self.focus_generation();
        self.focus = to;
    }

    /// Whether `id` (a widget, or a focus scope: a dialog) is in focus scope `scope`: it is
    /// `scope`, was placed in it, or in a scope placed in it (a dialog drawn in a dialog's
    /// content), this frame or last.
    pub(crate) fn in_scope(&self, id: Id, scope: Id) -> bool {
        let mut at = id;
        // (Deep enough for any dialogs in dialogs; a scope placed in itself doesn't loop)
        for _ in 0..64 {
            if at == scope {
                return true;
            }
            match self.scopes.get(&at).or(self.scopes_prev.get(&at)) {
                Some(&s) if s != at => at = s,
                _ => return false,
            }
        }
        false
    }

    /// Drops the state of widgets not drawn for `forget_after` frames (looked for a few times
    /// in that span), keeping the kinds kept until the app ends: a collapsing section's open
    /// state, a split's or column's size, a scroll area's or list's place, and the like.
    fn forget_unseen(&mut self) {
        let after = if self.forget_after == 0 { FORGET_AFTER } else { self.forget_after };
        if !self.frame.is_multiple_of((after / 4).max(1)) {
            return;
        }
        let now = self.frame;
        let seen = &mut self.data_seen;
        self.data.retain(|id, v| {
            let last = *seen.entry(*id).or_insert(now);
            let kept = crate::widgets::kept_state((**v).type_id());
            let unseen = now.saturating_sub(last) >= after;
            // (What a kept kind holds for parts not drawn for as long goes too: notes of rows,
            // and a list's measured heights once the list itself isn't drawn)
            if kept {
                crate::widgets::forget_within(&mut **v, now, after);
                if unseen {
                    crate::widgets::trim_unseen(&mut **v);
                }
            }
            // A kept kind holding only what its widget starts with (a section never opened or
            // shut, a scroll area at its top) is no more use than none: kept, every widget ever
            // drawn with an id made from data would add one for good
            !unseen || (kept && !crate::widgets::at_rest(&**v))
        });
        let data = &self.data;
        seen.retain(|id, _| data.contains_key(id));
    }
}

pub struct Context {
    pub theme: Theme,
    pub fonts: Fonts,
    /// The app's key bindings, which `Ui::action` and the code editor go by.
    pub keymap: crate::keymap::Keymap,
    pub(crate) input: UiInput,
    pub(crate) memory: Memory,
    pub(crate) painter: Painter,
    pub(crate) prev_pointer: Option<Vec2>,
    /// The last frame time that was a number (`UiInput::time` that isn't stands for it).
    last_time: f64,
    pub(crate) output: FrameOutput,
    pub(crate) access: AccessTree,
    pixels_per_point: f32,
    /// Tab and Shift+Tab move keyboard focus between widgets (on by default). An app that uses
    /// Tab itself while nothing has focus turns it off.
    pub tab_navigation: bool,
    /// Tab past the last widget goes round to the first (on by default). A UI beside others in
    /// its window (a webview) turns it off: Tab then leaves it (`FrameOutput::tab_out`), except
    /// within a modal dialog.
    pub tab_wraps: bool,
    /// The heading font stack last looked for, the font found for it (see
    /// `Theme::heading_family`), and `Fonts::generation` then, so a theme set afresh each frame
    /// doesn't look again until fonts are added or the system's are turned on or off. Looked for
    /// again then even when one was found, while the theme still has it.
    heading_family_found: Option<(&'static [&'static str], Option<crate::text::FontId>, u64)>,
    /// The page last painted (`Ui::paint_background`), whose texture and glows a see-through
    /// glass segment shows blurred.
    pub(crate) page: Option<Rect>,
    /// Popups are drawn on their own (`FrameOutput::popups`), not in the frame.
    separate_popups: bool,
    /// Where something drawn over the UI covers it from, down (`set_covered_below`).
    covered_below: Option<f32>,
    /// The bottom of the last scroll area drawn that made room for what's covered (`covered_below`), for the areas
    /// round it: an area whose content ends with that area needs no room of its own.
    pub(crate) cover_room_at: Option<f32>,
    /// The whole window, in the frame's points, as the host gives it (`set_window_rect`).
    host_window: Option<Rect>,
    /// Input events given for a frame that wait for the frames after it (see `begin_frame`).
    pub(crate) held_input: crate::input::InputQueue,
    /// Images loaded by the app (`load_image`), and the id the next one gets.
    images: LoadedImages,
    /// The selection of text outside fields (labels, headings, rich text), shared by them all.
    pub(crate) text_select: crate::widgets::TextSelect,
    next_image: u32,
    /// Images let go of where no frame is drawn (`image_freer`), freed as the next frame begins.
    let_go: ImageFreer,
    /// Each frame takes all the events it's given (for tests of a widget's own handling of
    /// several keys in one frame).
    #[cfg(test)]
    pub(crate) whole_input: bool,
}

/// Frees images of the context it came from (`Context::image_freer`) from where no frame is drawn, such as an
/// owner of images being dropped: each is freed as that context's next frame begins. Kept by an owner, freeing
/// through it never reaches another context's images, and freeing one twice, or one already freed, does nothing.
#[derive(Clone, Default)]
pub struct ImageFreer(Arc<std::sync::Mutex<Vec<crate::paint::TextureId>>>);

impl ImageFreer {
    /// Frees `id` as its context's next frame begins.
    pub fn free(&self, id: crate::paint::TextureId) {
        if let Ok(mut ids) = self.0.lock() {
            ids.push(id);
        }
    }

    fn take(&self) -> Vec<crate::paint::TextureId> {
        self.0.lock().map(|mut ids| std::mem::take(&mut *ids)).unwrap_or_default()
    }
}

impl Default for Context {
    fn default() -> Self {
        Context::new()
    }
}

/// Whether `p` is on one of `rects` (popups) where it takes the pointer: all of it, or only the
/// parts `hits` names for it.
pub(crate) fn on_popup_in(rects: &[(Id, Rect)], hits: &HashMap<Id, Vec<Rect>>, p: Vec2) -> bool {
    rects.iter().any(|(id, r)| r.contains(p) && hits.get(id).is_none_or(|parts| parts.iter().any(|h| h.contains(p))))
}

impl Context {
    pub fn new() -> Context {
        Context {
            theme: Theme::default(),
            keymap: crate::keymap::Keymap::default(),
            // (Never the system's fonts in this crate's unit tests, which need nothing installed)
            #[cfg(not(test))]
            fonts: Fonts::new(),
            #[cfg(test)]
            fonts: crate::text::test_fonts(),
            input: UiInput::default(),
            memory: Memory::default(),
            painter: Painter::default(),
            prev_pointer: None,
            last_time: 0.0,
            output: FrameOutput::default(),
            access: AccessTree::new(),
            pixels_per_point: 1.0,
            tab_navigation: true,
            tab_wraps: true,
            heading_family_found: None,
            page: None,
            separate_popups: false,
            covered_below: None,
            cover_room_at: None,
            host_window: None,
            held_input: crate::input::InputQueue::new(),
            images: LoadedImages::default(),
            text_select: Default::default(),
            next_image: LOADED_IMAGE_IDS,
            let_go: ImageFreer::default(),
            #[cfg(test)]
            whole_input: false,
        }
    }

    /// Gives the renderers `width` × `height` pixels to draw with `ui.image` and
    /// `ui.paint_image` (an image file decoded with `images::decode`, say), RGBA, 8 bits a
    /// channel, not premultiplied, rows top to bottom, in sRGB as image files and decoders give
    /// them (drawn as they are, as every colour the UI draws is). A renderer uploads it as it prepares the
    /// next frame, and keeps it until `free_image`. None when `rgba` doesn't hold exactly that
    /// many pixels (fewer or more), or either side is 0. A renderer leaves out an image larger than its device's
    /// largest texture: scale one down before giving it.
    pub fn load_image(&mut self, width: u32, height: u32, rgba: Vec<u8>) -> Option<crate::paint::TextureId> {
        // (Too many pixels to count in bytes is never the buffer given)
        let bytes = (width as u64).checked_mul(height as u64).and_then(|n| n.checked_mul(4));
        if width == 0 || height == 0 || bytes != Some(rgba.len() as u64) {
            return None;
        }
        // (The next id no image holds: counted round past the last, one still loaded is passed
        // over, 2026-12-03: it was replaced)
        let after = |id: u32| id.checked_add(1).unwrap_or(LOADED_IMAGE_IDS);
        let mut id = self.next_image;
        while self.images.contains_key(&id) {
            id = after(id);
        }
        self.next_image = after(id);
        Arc::make_mut(&mut self.images).insert(id, Arc::new(ImageData { width, height, rgba }));
        Some(crate::paint::TextureId(id))
    }

    /// Frees this context's images from where no frame is drawn (`ImageFreer`).
    pub fn image_freer(&self) -> ImageFreer {
        self.let_go.clone()
    }

    /// Drops an image `load_image` gave: renderers drop its texture with the next frame.
    pub fn free_image(&mut self, id: crate::paint::TextureId) {
        if self.images.contains_key(&id.0) {
            Arc::make_mut(&mut self.images).remove(&id.0);
        }
    }

    /// Draws popups (menus, dropdowns, tooltips, dialogs, toasts) on their own, each with its
    /// place, in `FrameOutput::popups` rather than in the frame: for a window whose main
    /// surface is covered (a webview over it), which shows them in surfaces of their own. The
    /// pointer over one comes back as `UiInput::popup_pointer`.
    pub fn set_separate_popups(&mut self, on: bool) {
        self.separate_popups = on;
    }

    /// Something over the UI (a logo standing up out of a bar under it) covers it from `y` (in the frame's points)
    /// down, until set to None: a scroll area whose view reaches below `y` has that much more room at its end, so what's
    /// at its bottom can be scrolled up clear of it. Set it before drawing what it covers, and None after.
    pub fn set_covered_below(&mut self, y: Option<f32>) {
        self.covered_below = y.filter(|y| y.is_finite());
    }

    /// Where something over the UI covers it from (`set_covered_below`).
    pub fn covered_below(&self) -> Option<f32> {
        self.covered_below
    }

    /// Whether popups are drawn on their own (`set_separate_popups`).
    pub fn separate_popups(&self) -> bool {
        self.separate_popups
    }

    /// The whole window, in the frame's points, when the UI is one part of it (a nav beside a
    /// page, each a surface of its own) and its popups are shown over the rest of the window
    /// (`set_separate_popups`, each in a surface of its own): popups are placed and sized within
    /// it, dialogs are centred over it, and toasts go to its corner, as they would with the UI
    /// filling the window. None (the start): the root UIs' rects are the window.
    pub fn set_window_rect(&mut self, window: Option<Rect>) {
        self.host_window = window.filter(|r| r.is_positive() && [r.min.x, r.min.y, r.max.x, r.max.y].iter().all(|v| v.is_finite()));
    }

    /// The whole window in the frame's points when the UI is one part of it (`set_window_rect`), else None: what a
    /// floating layer (a Help bubble) may be moved within, over the window's other parts.
    pub fn host_window_rect(&self) -> Option<Rect> {
        self.host_window
    }

    /// Where a point `local` to popup `id`'s surface (from its top left) is in the frame, as the
    /// popup was last drawn; None when it isn't open.
    pub fn popup_to_frame(&self, id: Id, local: Vec2) -> Option<Vec2> {
        self.popup_rects().iter().find(|(p, _)| *p == id).map(|(_, r)| r.min + local)
    }

    /// Every popup drawn in the last frame ended, bottom to top, with where it was (none when
    /// that frame drew none).
    pub fn popup_rects(&self) -> &[(Id, Rect)] {
        // (During a frame, its own list isn't finished)
        if self.memory.in_frame { &self.memory.popup_rects_prev } else { &self.memory.popup_rects }
    }

    /// Where popup `id`, drawn in the last frame ended, takes the pointer, when only on some parts
    /// of it (`Ui::floating_parts`, the toasts): None when it takes it all over. A window showing
    /// popups in surfaces of their own lets the pointer through elsewhere (2026-12-07: FabricGtk's
    /// widget for the Help bubble's page-wide area took every click on the page).
    pub fn popup_hits(&self, id: Id) -> Option<&[Rect]> {
        let hits = if self.memory.in_frame { &self.memory.popup_hits_prev } else { &self.memory.popup_hits };
        hits.get(&id).map(Vec::as_slice)
    }

    /// Whether `p` is on a popup drawn in the last frame ended where it takes the pointer: a
    /// popup taking it only over some parts of it (`Ui::floating_parts`, the toasts) doesn't
    /// count between them (2026-12-07: a press on a page under the Help bubble's area was taken
    /// as one on a popup, so the floating Tools drawer never closed on it).
    pub fn on_popup(&self, p: Vec2) -> bool {
        let hits = if self.memory.in_frame { &self.memory.popup_hits_prev } else { &self.memory.popup_hits };
        on_popup_in(self.popup_rects(), hits, p)
    }

    /// Whether a widget in popup `area` (None: under every popup) is kept from the pointer at
    /// `p` by a popup over it (drawn later last frame), or because the pointer is on another
    /// popup's own surface.
    pub(crate) fn pointer_blocked(&self, p: Vec2, area: Option<Id>) -> bool {
        if let Some(on) = self.memory.pointer_popup {
            return area != Some(on);
        }
        let rects = &self.memory.popup_rects_prev;
        let from = match area {
            None => 0,
            // (A popup opened this frame is over every one drawn last frame)
            Some(a) => match rects.iter().position(|(id, _)| *id == a) {
                Some(i) => i + 1,
                None => return false,
            },
        };
        on_popup_in(&rects[from..], &self.memory.popup_hits_prev, p)
    }

    /// The whole window as far as it's known: every root UI begun this frame and last (a modal
    /// dialog drawn in the first of them dims, and is centred over, all of them), and the window
    /// the host gives (`set_window_rect`). None before any is begun or given.
    pub fn window_rect(&self) -> Option<Rect> {
        let (now, prev) = (self.memory.screen_rect, self.memory.screen_rect_prev);
        let r = if prev.is_positive() { now.union(&prev) } else { now };
        let r = match self.host_window {
            Some(w) if r.is_positive() => r.union(&w),
            Some(w) => w,
            None => r,
        };
        r.is_positive().then_some(r)
    }

    pub fn pixels_per_point(&self) -> f32 {
        self.pixels_per_point
    }

    /// Screen pixels per UI point (the window's scale factor).
    pub fn set_pixels_per_point(&mut self, ppp: f32) {
        // (Not a number, or infinite: as it was)
        self.pixels_per_point = if ppp.is_finite() { ppp.max(0.1) } else { self.pixels_per_point };
        self.fonts.set_pixels_per_point(self.pixels_per_point);
        self.painter.ppp = self.pixels_per_point;
    }

    /// Starts a frame with this frame's input.
    ///
    /// A frame takes its events as `InputQueue` gives them, whatever input it's given: at most
    /// one key press (with its own text and input method events), ending at Tab, a screen
    /// reader's request, Alt tapped or the paste shortcut. Events past that are held for the
    /// frames after, ahead of their own, and the frame asks to be drawn again
    /// (`FrameOutput::needs_repaint`) until none are held. So every widget sees keys as it
    /// would with a frame each, from a host, an app or a test giving several at once. While
    /// events are held, a frame's button changes and wheel movement wait behind them too, each
    /// as `InputQueue` places it (a click a frame of its own, ahead of keys given with it), with
    /// the modifiers and pointer (in the window or on a popup's surface) they were given with.
    /// What waits is bounded, and dropped past its bounds, by the rules `InputQueue` sets out
    /// for every adapter: a host marks a key held repeating in `UiInput::key_repeats`, and only
    /// those are collapsed. A frame's button changes are split the same way when nothing is
    /// held (a button let go and pressed again within a frame is a click, then a press). The
    /// pointer and time are the frame's as given, but for a frame taking a click or wheel
    /// movement that waited: it sees the pointer where that was, and its clicks are timed by
    /// the frame they were given in (`UiInput::button_time`), while its time stays this frame's.
    pub fn begin_frame(&mut self, input: UiInput) {
        // (Images let go of since the last frame: still loaded until now, so no image loaded meanwhile took an id)
        for id in self.let_go.take() {
            self.free_image(id);
        }
        self.memory.frame += 1;
        self.memory.in_frame = true;
        self.input = self.frame_input(input);
        // (A chord waiting ends at any other key, before anything asks for keys)
        let keys: Vec<crate::input::Key> = self.input.events.iter().filter_map(|e| if let crate::input::InputEvent::Key(k) = e { Some(*k) } else { None }).collect();
        self.keymap.keys_came(self.input.modifiers, &keys);
        // Every number the host gives is made sane here, once, so no widget sees one that isn't
        // a number (a NaN pointer while a scrollbar is held would leave its offset NaN for
        // good): the wheel, the pointer, the pointer on a popup, and the time. (Pixels per point
        // are made sane as they're set, a root UI's rect as it's begun, and a screen reader's
        // numbers by the widget they set.)
        self.input.wheel = crate::input::sane_wheel(self.input.wheel);
        self.input.pointer = self.input.pointer.and_then(sane_point);
        self.input.popup_pointer = self.input.popup_pointer.and_then(|(id, p)| sane_point(p).map(|p| (id, p)));
        if self.input.time.is_finite() {
            // (A clock gone back takes the hover's start back as far, so a tooltip neither waits
            // that long again nor goes)
            if self.input.time < self.last_time {
                self.memory.hovered_since -= self.last_time - self.input.time;
            }
            self.last_time = self.input.time;
        } else {
            self.input.time = self.last_time;
        }
        // (Fonts put in `fonts` since lay out at this scale too; nothing changes when it's the same)
        self.fonts.set_pixels_per_point(self.pixels_per_point);
        self.painter.ppp = self.pixels_per_point;
        // (An atlas that filled last frame starts again before anything of this one is placed)
        self.fonts.begin_frame_at(self.input.time);
        let (p, q) = (self.input.primary, self.input.secondary);
        self.memory.had_input = !self.input.events.is_empty() || p.pressed || p.released || q.pressed || q.released;
        self.memory.had_access = self.input.events.iter().any(|e| matches!(e, InputEvent::Access(_)));
        self.output = FrameOutput::default();
        self.memory.focus_claimed = false;
        self.memory.hovered_this_frame = None;
        self.memory.pointer_target = None;
        self.memory.active_seen = false;
        self.memory.popup_rects_prev = std::mem::take(&mut self.memory.popup_rects);
        self.memory.popup_hits_prev = std::mem::take(&mut self.memory.popup_hits);
        if self.memory.screen_rect.is_positive() {
            self.memory.screen_rect_prev = self.memory.screen_rect;
        }
        self.memory.screen_rect = Rect::NOTHING;
        // The pointer on a popup's own surface: where that is in the frame
        self.memory.pointer_popup = None;
        if let Some((id, local)) = self.input.popup_pointer {
            let at = self.memory.popup_rects_prev.iter().find(|(p, _)| *p == id).map(|(_, r)| r.min + local);
            self.input.pointer = at;
            self.memory.pointer_popup = at.map(|_| id);
        }
        self.memory.focus_order.clear();
        self.memory.clickable_now.clear();
        self.memory.hidden_stops.clear();
        let mut targets = std::mem::take(&mut self.memory.focus_targets);
        targets.extend(self.memory.focusable_now.drain());
        self.memory.focus_targets_prev = targets;
        self.memory.scopes_prev = std::mem::take(&mut self.memory.scopes);
        self.memory.on_top_prev = std::mem::take(&mut self.memory.on_top);
        self.memory.hit_rects.clear();
        self.memory.revealable.clear();
        self.memory.focus_ring = None;
        self.memory.focus_drawn = None;
        self.memory.modal_scope_prev = self.memory.modal_scope.take();
        self.access = AccessTree::new();
        self.load_heading_font();
        if self.input.primary.pressed || self.input.secondary.pressed {
            self.memory.focus_visible = false;
        }
        // A screen reader's requests reach only what was drawn in an open modal dialog (and the
        // dialog itself), as Tab does, and what was drawn over it (toasts), as the pointer does;
        // focus stays in the dialog, so a toast is pressed but not focused (as Tab passes it by)
        if let Some(scope) = self.memory.modal_scope_prev {
            let m = &self.memory;
            self.input.events.retain(|e| match e {
                InputEvent::Access(r) => m.in_scope(r.target, scope) || (r.action != AccessAction::Focus && m.on_top_prev.contains(&r.target)),
                _ => true,
            });
        }
        // A screen reader moving focus, to a widget that can take it
        let mut i = 0;
        while i < self.input.events.len() {
            match &self.input.events[i] {
                InputEvent::Access(r) if matches!(r.action, AccessAction::Focus | AccessAction::Blur) => {
                    if r.action == AccessAction::Focus {
                        if self.memory.focus_targets_prev.contains(&r.target) {
                            self.memory.set_focus(Some(r.target));
                            self.memory.focus_visible = true;
                            self.memory.reveal_focus = true;
                        }
                    } else if self.memory.focus == Some(r.target) {
                        self.memory.set_focus(None);
                    }
                    self.input.events.remove(i);
                }
                _ => i += 1,
            }
        }
        let held = if self.memory.active_secondary { self.input.secondary } else { self.input.primary };
        if self.memory.active.is_some() && !held.down && !held.released {
            // The button went up outside any frame we saw
            self.memory.active = None;
            self.memory.active_dragged = false;
        }
        crate::widgets::dnd::begin_frame(self);
        crate::widgets::text_select_begin_frame(self);
        self.memory.focus_start = self.memory.focus;
        self.memory.focus_generation();
    }

    /// This frame's share of `input` and the events held from before it (see `begin_frame`).
    fn frame_input(&mut self, input: UiInput) -> UiInput {
        #[cfg(test)]
        if self.whole_input {
            return input;
        }
        // (Used as it is only when the queue would give it whole: a button let go and pressed
        // again, or both changed, are frames of their own)
        if input.is_one_frame() && !self.held_input.has_events() {
            return input;
        }
        // (The buttons as the last frame saw them, for changes still waiting)
        let down = [self.input.primary.down, self.input.secondary.down];
        self.held_input.frame(input, down)
    }

    /// Whether input events given for a frame are held for frames still to come (see
    /// `begin_frame`).
    pub fn has_held_input(&self) -> bool {
        self.held_input.has_events()
    }

    /// Loads the theme's heading font from its font stack, when the theme names one and has no
    /// heading font yet, or still has the one found here before fonts changed (a family earlier
    /// in the stack may have been added since, or the one found may no longer be usable). A
    /// heading font the app set is kept.
    fn load_heading_font(&mut self) {
        let family = self.theme.heading_family;
        if family.is_empty() {
            return;
        }
        if let Some(font) = self.theme.heading_font {
            let found_here = matches!(self.heading_family_found, Some((f, Some(found), _)) if f == family && found == font);
            if !found_here {
                return;
            }
        }
        let font = match self.heading_family_found {
            Some((f, font, generation)) if f == family && generation == self.fonts.generation() => font,
            _ => {
                let font = self.fonts.load_family(family);
                self.heading_family_found = Some((family, font, self.fonts.generation()));
                font
            }
        };
        self.theme.heading_font = font;
    }

    /// A UI filling `rect` (in points). Call as many times as you have panels.
    pub fn ui(&mut self, rect: Rect, id_source: impl Hash) -> Ui<'_> {
        Ui::root(self, rect, Id::new(id_source))
    }

    /// Ends the frame: what to draw and what the app should know.
    pub fn end_frame(&mut self) -> FrameOutput {
        crate::widgets::dnd::end_frame(self);
        // (Before presses are counted: a press here is this frame's)
        crate::widgets::text_select_end_frame(self);
        self.output.images = self.images.clone();
        let input = self.input.clone_state();
        // A click that no widget took clears focus and closes popups
        if input.primary.pressed && !self.memory.focus_claimed {
            self.memory.set_focus(None);
            self.memory.focus_generation();
        }
        self.memory.presses += u64::from(input.primary.pressed) + u64::from(input.secondary.pressed) + u64::from(input.other_presses);
        let held = if self.memory.active_secondary { input.secondary } else { input.primary };
        if held.released {
            self.memory.active = None;
            self.memory.active_dragged = false;
        }
        if self.memory.hovered_this_frame != self.memory.hovered {
            self.memory.hovered = self.memory.hovered_this_frame;
            self.memory.hovered_since = input.time;
        }
        // Text or icons the glyph atlas had no room for are drawn next frame, once it starts
        // again, and characters the system's fonts are still to be searched for over the next
        if self.fonts.needs_another_frame() {
            self.output.needs_repaint = true;
        }
        // Those left out of a fresh atlas are tried again in a while (a screen that needs more
        // than it holds isn't drawn again every frame)
        if let Some(wait) = self.fonts.retry_wait() {
            self.request_repaint_after(wait);
        }
        // A tooltip may be waiting to show (never, with tooltips turned off): a frame then, not
        // every frame meanwhile (2026-12-07: the pointer resting on any widget drew frames
        // without end)
        let waited = input.time - self.memory.hovered_since;
        if self.memory.hovered.is_some() && self.theme.tooltip_delay.is_finite() && waited < self.theme.tooltip_delay {
            self.request_repaint_after(self.theme.tooltip_delay - waited);
        }
        // The focused widget's ring, over what it drew (before Tab moves focus on: the widget
        // focused next draws its ring next frame)
        if let (Some((rect, clip, layer, area)), true, Some(_)) = (self.memory.focus_ring, self.memory.focus_visible, self.memory.focus) {
            let (c, w, r) = (self.theme.focus_ring, self.theme.focus_ring_width, self.theme.radius);
            self.painter.in_area(area, |p| p.rect_stroke(layer, clip.expand(w + 1.0), rect.expand(w), c, r + w, w));
        }
        // A modal dialog open on a frame with input: the app may close it after drawing it (a
        // button in it), which only the next frame sees. Drawn again at once, so the next key
        // isn't taken for one behind it.
        if self.memory.modal_scope.is_some() && self.memory.had_input {
            self.output.needs_repaint = true;
        }
        // A screen reader's request: what it did may change what the app draws after the widget it was for (a row
        // chosen, drawn so the next frame), and no other input follows it, as the pointer's release or a key's does.
        // Drawn again at once, so the screen reader is told what came of it (2026-12-10: a tree's row chosen by a
        // screen reader stayed unchosen to it until something else drew)
        if self.memory.had_access {
            self.output.needs_repaint = true;
        }
        // A dropdown or menu whose widget wasn't drawn this frame closes (it would otherwise
        // open again where it was when the widget is drawn later)
        if let Some(p) = self.memory.open_popup
            && !self.memory.popup_rects.iter().any(|(id, _)| *id == p)
        {
            self.memory.open_popup = None;
        }
        // Events held for the frames after this one (see `begin_frame`)
        if self.held_input.has_events() {
            self.output.needs_repaint = true;
        }
        crate::widgets::menu_end_frame(self);
        // (Only a widget drawn this frame is in sight: none recorded is none, 2026-12-03: an old
        // one focused again later counted as in view)
        self.memory.focus_in_sight = self.memory.focus_drawn.take().filter(FocusDrawn::in_sight).map(|d| d.id);
        self.memory.forget_unseen();
        self.drop_unseen_focus();
        self.drop_focus_behind_modal();
        self.tab_focus();
        self.memory.focus_generation();
        self.reveal_asked();
        let focus = self.memory.focus;
        if let Some(n) = focus.and_then(|f| self.access.get_mut(f)) {
            n.focused = true;
        }
        self.access.focus = focus.filter(|f| self.access.get(*f).is_some());
        // A widget with focus takes keys: a field typed into, a list or tree moved in with the
        // arrows, a button pressed with Enter
        self.output.wants_keyboard |= self.memory.focus.is_some();
        self.output.wants_pointer |= self.memory.active.is_some();
        self.prev_pointer = input.pointer;
        // Popups coming move on, and those gone this frame are drawn going (taking nothing)
        crate::widgets::motion_end_frame(self);
        // Popups behind the open modal dialog (outside it, and not opened from what's in it) are
        // drawn under it, wherever they were drawn in the frame, and hit under it
        let (m, modal) = (&self.memory, self.memory.modal_scope);
        self.painter.rank_areas(|id, scope| modal.is_some_and(|modal| !m.in_scope(id, modal) && !scope.is_some_and(|s| m.in_scope(s, modal))));
        // Popups are hit in the order they're drawn: a submenu, opened inside its menu and ended
        // before it, is still over it
        let painter = &self.painter;
        self.memory.popup_rects.sort_by_key(|(id, _)| painter.area_rank(*id).unwrap_or(usize::MAX));
        let (quads, cmds, popups) = self.painter.finish_with(self.separate_popups);
        let mut out = std::mem::take(&mut self.output);
        out.quads = quads;
        out.cmds = cmds;
        out.popups = popups;
        // (Each with the images it may draw, for a renderer of its own, 2026-12-03)
        for p in &mut out.popups {
            p.images = out.images.clone();
        }
        out.access = std::mem::replace(&mut self.access, AccessTree::new());
        self.memory.in_frame = false;
        out
    }

    /// Drops keyboard focus from a widget no longer drawn (a button in a section that closed),
    /// so its keys go back to the app. A widget not drawn for two frames in a row is gone.
    fn drop_unseen_focus(&mut self) {
        let Some(f) = self.memory.focus else {
            self.memory.focus_unseen = 0;
            return;
        };
        let seen = self.memory.focusable_now.contains(&f) || self.access.get(f).is_some() || self.memory.focus_ring.is_some();
        if seen {
            self.memory.focus_unseen = 0;
            return;
        }
        self.memory.focus_unseen = self.memory.focus_unseen.saturating_add(1);
        if self.memory.focus_unseen >= 2 {
            self.memory.set_focus(None);
            self.memory.focus_visible = false;
            self.memory.focus_unseen = 0;
        }
    }

    /// Drops keyboard focus from a widget drawn this frame outside the open modal dialog (focus
    /// given to what's behind it, or a dialog opened over a focused field), so from the next
    /// frame on nothing behind the dialog takes keys: text fields and editors included, which
    /// read focus themselves. A widget focused but not yet drawn is left alone (it may be drawn
    /// in the dialog next frame).
    fn drop_focus_behind_modal(&mut self) {
        let (Some(modal), Some(f)) = (self.memory.modal_scope, self.memory.focus) else { return };
        let drawn = self.memory.hit_rects.contains_key(&f) || self.access.get(f).is_some();
        if drawn && !self.memory.in_scope(f, modal) {
            self.memory.set_focus(None);
            self.memory.focus_visible = false;
        }
    }

    /// Tab and Shift+Tab left over from the frame (no widget used them) move focus along this
    /// frame's Tab order, within a modal dialog when one is open.
    fn tab_focus(&mut self) {
        if !self.tab_navigation {
            return;
        }
        let tabs = self.input.events.iter().filter(|e| matches!(e, InputEvent::Key(Key::Tab))).count();
        // (Ctrl+Tab, and Command or Alt with Tab, are the app's or the system's: on macOS Ctrl
        // isn't the command key, so it's checked on its own)
        let m = self.input.modifiers;
        if tabs == 0 || m.command || m.ctrl || m.alt {
            return;
        }
        let scope = self.memory.modal_scope.or(self.memory.modal_scope_prev);
        // (An id placed twice, the app's mistake, is one stop, where it was first placed: Tab
        // from it goes on, never back to its first place and round again)
        let mut placed = HashSet::new();
        // (A modal dialog's own widgets, and those of dialogs drawn in it)
        let m = &self.memory;
        let in_modal = |s: Option<Id>| scope.is_none_or(|scope| s.is_some_and(|s| m.in_scope(s, scope)));
        let order: Vec<Id> = m.focus_order.iter().filter(|(id, s)| in_modal(*s) && placed.insert(*id)).map(|(id, _)| *id).collect();
        // (Out of view where nothing can scroll to it: passed over)
        let reachable = |i: usize| !self.memory.hidden_stops.contains(&order[i]);
        let (n, back) = (order.len(), self.input.modifiers.shift);
        // Tab past either end goes round, or (`tab_wraps` off, and no modal dialog open) leaves
        let wraps = self.tab_wraps || scope.is_some();
        let way_out = if back { TabOut::Backward } else { TabOut::Forward };
        let mut left = None;
        let mut at = self.memory.focus.and_then(|f| order.iter().position(|&o| o == f));
        if !(0..n).any(reachable) {
            if wraps {
                return;
            }
            // Nothing to stop at: Tab goes on past the UI
            left = Some(way_out);
        } else {
            'tabs: for _ in 0..tabs {
                loop {
                    let next = match (at, back) {
                        (None, false) => Some(0),
                        (None, true) => Some(n - 1),
                        (Some(i), false) => (i + 1 < n).then_some(i + 1).or(wraps.then_some(0)),
                        (Some(i), true) => i.checked_sub(1).or(wraps.then_some(n - 1)),
                    };
                    let Some(i) = next else {
                        left = Some(way_out);
                        break 'tabs;
                    };
                    at = Some(i);
                    if reachable(i) {
                        break;
                    }
                }
            }
        }
        self.input.events.retain(|e| !matches!(e, InputEvent::Key(Key::Tab)));
        if left.is_some() {
            self.output.needs_repaint |= self.memory.focus.is_some();
            self.memory.set_focus(None);
            self.memory.focus_visible = false;
            self.output.tab_out = left;
            return;
        }
        let to = at.map(|i| order[i]);
        // Drawn again at once: the ring, and the input method, are the newly focused widget's
        // (this frame's were drawn before Tab moved focus)
        self.output.needs_repaint |= to != self.memory.focus || !self.memory.focus_visible;
        self.memory.set_focus(to);
        self.memory.focus_visible = true;
        self.memory.reveal_focus = true;
    }

    /// A screen reader's request to scroll a widget into view that no widget took (widgets in a
    /// scroll area leave it to the area): the widget is scrolled to as it's drawn next frame.
    fn reveal_asked(&mut self) {
        let asked = self.input.events.iter().rev().find_map(|e| match e {
            InputEvent::Access(r) if r.action == AccessAction::ScrollIntoView && self.memory.revealable.contains(&r.target) => Some(r.target),
            _ => None,
        });
        if asked.is_some() {
            self.memory.reveal_asked = asked;
            self.output.needs_repaint = true;
        }
        self.input.events.retain(|e| !matches!(e, InputEvent::Access(r) if r.action == AccessAction::ScrollIntoView));
    }

    /// Whether `key` was pressed this frame with exactly `modifiers` held (see
    /// `Modifiers::matches`). The press is taken, so nothing else acts on it too.
    pub fn consume_shortcut(&mut self, modifiers: Modifiers, key: Key) -> bool {
        if !self.input.modifiers.matches(modifiers) {
            return false;
        }
        self.consume_key(key)
    }

    /// Whether `key` was pressed this frame with no command, Ctrl or Alt held (Shift may be);
    /// the press is taken. Widgets act on Enter and Space this way, so Ctrl+Enter stays the app's
    /// shortcut rather than pressing the focused button.
    pub fn consume_plain_key(&mut self, key: Key) -> bool {
        let m = self.input.modifiers;
        if m.command || m.ctrl || m.alt {
            return false;
        }
        self.consume_key(key)
    }

    /// Whether `key` was pressed this frame, whatever modifiers are held; the press is taken.
    pub fn consume_key(&mut self, key: Key) -> bool {
        match self.input.events.iter().position(|e| *e == InputEvent::Key(key)) {
            Some(i) => {
                self.input.events.remove(i);
                true
            }
            None => false,
        }
    }

    /// A screen reader's request for widget `id` this frame matching `want`, taken.
    pub(crate) fn take_access_request(&mut self, id: Id, want: impl Fn(&AccessAction) -> bool) -> Option<AccessAction> {
        let i = self.input.events.iter().position(|e| matches!(e, InputEvent::Access(r) if r.target == id && want(&r.action)))?;
        match self.input.events.remove(i) {
            InputEvent::Access(r) => Some(r.action),
            _ => None,
        }
    }

    /// Whether keyboard focus came from the keyboard (its ring is drawn).
    pub fn focus_visible(&self) -> bool {
        self.memory.focus_visible
    }

    /// Whether Tab could reach a widget in the last frame ended: a host moving keyboard focus
    /// through its own widgets passes over a UI with none.
    pub fn has_tab_stops(&self) -> bool {
        self.memory.focus_order.iter().any(|(id, _)| !self.memory.hidden_stops.contains(id))
    }

    /// The widget with keyboard focus.
    pub fn focused(&self) -> Option<Id> {
        self.memory.focus
    }

    /// The widget a press where the pointer was in the last frame goes to: the first enabled one drawn there that takes
    /// presses (a button before the row it's in), not under a popup or behind a modal dialog. None over nothing that does. For what drives a UI by its
    /// pointer (a recording, a test) to know it's on the widget it means and not one drawn over it.
    pub fn pointer_target(&self) -> Option<Id> {
        self.memory.pointer_target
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
        self.memory.data_seen.insert(id, self.memory.frame);
        let entry = self.memory.data.entry(id).or_insert_with(|| Box::new(T::default()));
        if !entry.is::<T>() {
            *entry = Box::new(T::default());
        }
        entry.downcast_mut::<T>().unwrap()
    }

    /// Widget `id`'s state taken out of memory (`Default` when it has none, or another type's),
    /// for a widget that keeps nothing while at rest: it's put back with `state` only when
    /// there's something to keep.
    pub(crate) fn take_state<T: Default + Send + 'static>(&mut self, id: Id) -> T {
        self.memory.data_seen.remove(&id);
        match self.memory.data.remove(&id).map(|b| b.downcast::<T>()) {
            Some(Ok(v)) => *v,
            _ => T::default(),
        }
    }

    /// Asks for a frame `seconds` after this one with nothing happening
    /// (`FrameOutput::repaint_after`), keeping the soonest asked for this frame. Ignored when
    /// `seconds` isn't a number or is below zero.
    pub fn request_repaint_after(&mut self, seconds: f64) {
        if seconds.is_nan() || seconds < 0.0 {
            return;
        }
        let soonest = self.output.repaint_after.filter(|s| !s.is_nan()).map_or(seconds, |s| s.min(seconds));
        self.output.repaint_after = Some(soonest);
    }

    pub fn input(&self) -> &UiInput {
        &self.input
    }

    /// Whether `id` has keyboard focus.
    pub fn has_focus(&self, id: Id) -> bool {
        self.memory.focus == Some(id)
    }
    pub fn request_focus(&mut self, id: Id) {
        // (Seen moving: from where it was, to here)
        self.memory.set_focus(Some(id));
        self.memory.focus_generation();
        self.memory.focus_claimed = true;
        self.memory.reveal_focus = false;
    }
    /// Focus `id` as the keyboard would, its ring drawn and scrolled into view (a dialog
    /// focusing its first button).
    pub fn request_focus_visible(&mut self, id: Id) {
        self.request_focus(id);
        self.memory.focus_visible = true;
        self.memory.reveal_focus = true;
    }
    /// Focus given back to `to` (a dialog, menu, dropdown or colour picker closing, to what had
    /// it before): scrolled into view when next drawn, as keys reach only a widget in view
    /// (2026-12-03: the window shrank while a dialog was open, and Enter on the button focus
    /// went back to, out of view, did nothing).
    pub(crate) fn give_focus_back(&mut self, to: Option<Id>) {
        self.memory.set_focus(to);
        if to.is_some() {
            self.memory.reveal_focus = true;
        }
    }
    pub fn surrender_focus(&mut self, id: Id) {
        if self.memory.focus == Some(id) {
            self.memory.set_focus(None);
            self.memory.focus_generation();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::vec2;
    use crate::access::Role;
    use crate::testing::Driver;
    use crate::input::ButtonState;

    /// The widget a press goes to is the one drawn over the rest where the pointer is, and none that's disabled; in a
    /// list, a row's button before the row, and the row before the list. A click there presses that one.
    #[test]
    fn the_pointers_target_is_the_widget_a_press_there_reaches() {
        let mut h = crate::Harness::new_state(|ui, floating: &mut bool| {
            ui.button("Save");
            ui.add_enabled(false, |ui| ui.button("Off"));
            if *floating {
                ui.floating_area("help", Rect::from_min_size(vec2(0.0, 0.0), vec2(200.0, 60.0)), |ui| ui.button("Help on top"));
            }
        }, false);
        h.step();
        let (save, off) = (h.get(Role::Button, "Save"), h.get(Role::Button, "Off"));
        h.hover_at(save.rect.center());
        assert_eq!(h.ctx().pointer_target(), Some(save.id));
        h.hover_at(off.rect.center());
        assert_eq!(h.ctx().pointer_target(), None, "disabled");
        h.hover_at(vec2(700.0, 500.0));
        assert_eq!(h.ctx().pointer_target(), None, "over nothing");
        *h.state_mut() = true;
        h.steps(2);
        h.hover_at(save.rect.center());
        let help = h.get(Role::Button, "Help on top").id;
        assert_eq!(h.ctx().pointer_target(), Some(help), "covered");

        let mut h = crate::Harness::new_state(|ui, (selection, opened): &mut (crate::widgets::Selection, bool)| {
            ui.virtual_list("files", crate::widgets::ListOptions::new("Files", 3).height(120.0), selection, |ui, row| {
                let i = row.index;
                ui.horizontal(|ui| {
                    ui.label(&format!("File {i}"));
                    *opened |= ui.button(&format!("Open {i}")).clicked();
                });
            });
        }, (crate::widgets::Selection::new(), false));
        h.step();
        let (button, row) = (h.get(Role::Button, "Open 1"), h.all(Role::ListBoxOption)[1].clone());
        h.hover_at(button.rect.center());
        assert_eq!(h.ctx().pointer_target(), Some(button.id), "a row's button");
        h.click_at(button.rect.center());
        assert!(h.state().1 && !h.state().0.is_selected(1), "the button is what's pressed");
        let at = vec2(row.rect.max.x - 30.0, row.rect.center().y);
        h.hover_at(at);
        assert_eq!(h.ctx().pointer_target(), Some(row.id), "a row");
        h.click_at(at);
        assert!(h.state().0.is_selected(1), "the row is what's pressed");
    }

    /// A screen reader's click is drawn again for: what it chose shows the frame after (a tree's row), and no other
    /// input follows it to draw that frame (2026-12-10: the row stayed unchosen to the screen reader).
    #[test]
    fn a_screen_readers_request_is_drawn_again_for_what_came_of_it() {
        use crate::access::{AccessAction, AccessRequest, Role};
        let mut h = crate::Harness::new_state(|ui, sel: &mut usize| {
            for (i, name) in ["root", "trunk"].iter().enumerate() {
                if ui.tree_node(i, name, *sel == i, false, false, |_| {}).clicked() {
                    *sel = i;
                }
            }
        }, 0);
        h.step();
        let target = h.get(Role::TreeItem, "trunk").id;
        let out = h.run(UiInput { events: vec![InputEvent::Access(AccessRequest { target, action: AccessAction::Click })], ..Default::default() });
        assert!(out.needs_repaint, "drawn again");
        assert_eq!(*h.state(), 1);
        h.step();
        assert_eq!(h.get(Role::TreeItem, "trunk").selected, Some(true));
        // A frame with no request asks for none
        assert!(!h.step().needs_repaint);
    }

    /// The focus generation moves on whenever focus is seen to move, and only then, so a widget
    /// that saw one number with focus, and another with focus again, knows it left meanwhile.
    #[test]
    fn the_focus_generation_moves_on_when_focus_moves() {
        let mut ctx = Context::new();
        let (a, b) = (Id::new("a"), Id::new("b"));
        ctx.request_focus(a);
        let seen = ctx.memory.focus_generation();
        assert_eq!(ctx.memory.focus_generation(), seen, "still on A");
        ctx.request_focus(a);
        assert_eq!(ctx.memory.focus_generation(), seen, "given again where it was");
        ctx.request_focus(b);
        ctx.request_focus(a);
        assert!(ctx.memory.focus_generation() > seen, "to B and back to A");
        let seen = ctx.memory.focus_generation();
        ctx.surrender_focus(a);
        ctx.request_focus(a);
        assert!(ctx.memory.focus_generation() > seen, "let go and taken again");
    }

    /// Focus moved away and back with no check between (a menu's keys moving it to an item and
    /// back to the menu in one frame, a dialog letting go of it and its field taking it) still
    /// moves the generation on: every move goes through `set_focus`, which sees where it was.
    #[test]
    fn focus_moved_away_and_back_with_no_check_between_moves_the_generation_on() {
        let mut ctx = Context::new();
        let (a, b) = (Id::new("a"), Id::new("b"));
        ctx.memory.set_focus(Some(a));
        let seen = ctx.memory.focus_generation();
        ctx.memory.set_focus(Some(a));
        assert_eq!(ctx.memory.focus_generation(), seen, "set where it was");
        ctx.memory.set_focus(Some(b));
        ctx.memory.set_focus(Some(a));
        assert!(ctx.memory.focus_generation() > seen, "to B and back to A");
        let seen = ctx.memory.focus_generation();
        ctx.memory.set_focus(None);
        ctx.give_focus_back(Some(a));
        assert!(ctx.memory.focus_generation() > seen, "let go and given back");
    }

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
        // (A frame once a tooltip may show, not every frame until then)
        assert!(!over.needs_repaint && over.repaint_after.is_some_and(|w| w > 0.0 && w <= d.ctx.theme.tooltip_delay), "a tooltip may be waiting");
        assert_eq!(over.cursor, CursorIcon::PointingHand, "a button shows it can be clicked");
        assert!(!over.quads.is_empty() && !over.cmds.is_empty());
    }

    #[test]
    fn tab_and_shift_tab_move_focus_through_the_widgets_in_order_and_round() {
        let mut d = Driver::new();
        let mut on = false;
        let mut text = String::new();
        let mut ui = |ui: &mut crate::Ui| {
            let a = ui.button("One");
            ui.label("Not focusable");
            let b = ui.checkbox(&mut on, "Two");
            let c = ui.text_edit(&mut text, "Three");
            [a.id, b.id, c.id]
        };
        let ids = d.idle(&mut ui);
        let tab = |shift| UiInput { events: vec![InputEvent::Key(Key::Tab)], modifiers: Modifiers { shift, ..Default::default() }, ..Default::default() };
        let mut focus = Vec::new();
        for shift in [false, false, false, false, true, true] {
            d.frame(tab(shift), &mut ui);
            focus.push(d.ctx.focused());
        }
        let want = [ids[0], ids[1], ids[2], ids[0], ids[2], ids[1]].map(Some);
        assert_eq!(focus, want);
        assert!(d.ctx.focus_visible(), "focus from the keyboard shows its ring");
        let (_, out) = d.frame(Default::default(), &mut ui);
        assert_eq!(out.access.focus, Some(ids[1]));
        assert!(out.access.get(ids[1]).unwrap().focused);
        assert!(out.wants_keyboard, "keys go to the focused widget");
        let mut off = Driver::new();
        off.ctx.tab_navigation = false;
        off.idle(&mut ui);
        off.frame(tab(false), &mut ui);
        assert_eq!(off.ctx.focused(), None, "an app can keep Tab for itself");
    }

    #[test]
    fn tab_leaves_the_ui_at_either_end_when_it_doesnt_wrap() {
        let mut d = Driver::new();
        d.ctx.tab_wraps = false;
        let ui = |ui: &mut crate::Ui| [ui.button("One").id, ui.button("Two").id];
        let ids = d.idle(ui);
        let tab = |shift| UiInput { events: vec![InputEvent::Key(Key::Tab)], modifiers: Modifiers { shift, ..Default::default() }, ..Default::default() };
        let mut seen = Vec::new();
        for shift in [false, false, false, true, true, true] {
            let (_, out) = d.frame(tab(shift), ui);
            seen.push((d.ctx.focused(), out.tab_out));
        }
        assert_eq!(seen, [
            (Some(ids[0]), None),
            (Some(ids[1]), None),
            (None, Some(TabOut::Forward)),
            (Some(ids[1]), None),
            (Some(ids[0]), None),
            (None, Some(TabOut::Backward)),
        ]);
        // Wrapping (the default) never says Tab left
        let mut round = Driver::new();
        round.idle(ui);
        for _ in 0..3 {
            assert_eq!(round.frame(tab(false), ui).1.tab_out, None);
        }
        assert_eq!(round.ctx.focused(), Some(ids[0]));
        assert!(round.ctx.has_tab_stops());
        // A UI with nothing to stop at sends Tab straight on
        let mut empty = Driver::new();
        empty.ctx.tab_wraps = false;
        empty.idle(|ui| ui.label("Nothing to focus"));
        assert!(!empty.ctx.has_tab_stops());
        assert_eq!(empty.frame(tab(true), |ui| ui.label("Nothing to focus")).1.tab_out, Some(TabOut::Backward));
    }

    #[test]
    fn enter_or_space_press_the_focused_button_and_a_click_hides_the_ring() {
        let mut d = Driver::new();
        let clicks = std::cell::Cell::new(0);
        let mut ui = |ui: &mut crate::Ui| {
            if ui.button("Save").clicked() {
                clicks.set(clicks.get() + 1);
            }
        };
        d.idle(ui);
        d.frame(UiInput { events: vec![InputEvent::Key(Key::Tab)], ..Default::default() }, ui);
        d.frame(UiInput { events: vec![InputEvent::Key(Key::Enter)], ..Default::default() }, ui);
        d.frame(UiInput { events: vec![InputEvent::Key(Key::Space)], ..Default::default() }, ui);
        assert_eq!(clicks.get(), 2);
        d.click(vec2(290.0, 290.0), &mut ui);
        assert!(!d.ctx.focus_visible());
    }

    #[test]
    fn focus_on_a_widget_no_longer_drawn_is_dropped_and_the_keys_go_back_to_the_app() {
        let mut h = crate::Harness::new_state(
            |ui, show: &mut bool| {
                if *show {
                    ui.button("Save");
                }
            },
            true,
        );
        h.press(Key::Tab);
        assert!(h.output().wants_keyboard, "the button has focus");
        *h.state_mut() = false;
        h.steps(2);
        assert!(h.ctx().focused().is_none());
        assert!(!h.output().wants_keyboard, "keys are the app's again");
        // A widget focused a frame before it's first drawn (a dialog focusing its field) keeps it
        let mut later = crate::Harness::new_state(
            |ui, show: &mut bool| {
                if *show {
                    ui.push_id("late", |ui| ui.button("Late"));
                }
            },
            false,
        );
        let late = Id::new("root").with("late").with((crate::ui::AUTO, 1u64));
        later.ctx().request_focus(late);
        later.step();
        *later.state_mut() = true;
        later.steps(3);
        assert_eq!(later.get(Role::Button, "Late").id, late);
        assert_eq!(later.ctx().focused(), Some(late));
    }

    #[test]
    fn ctrl_enter_is_the_apps_shortcut_not_a_press_of_the_focused_button() {
        let mut h = crate::Harness::new_state(
            |ui, s: &mut (u32, u32)| {
                if ui.button("Delete").clicked() {
                    s.0 += 1;
                }
                if ui.shortcut(Modifiers::COMMAND, Key::Enter) {
                    s.1 += 1;
                }
            },
            (0, 0),
        );
        h.press(Key::Tab);
        h.shortcut(Modifiers::COMMAND, Key::Enter);
        assert_eq!(*h.state(), (0, 1));
        h.shortcut(Modifiers::SHIFT, Key::Enter);
        assert_eq!(*h.state(), (1, 1), "Shift may be held");
    }

    #[test]
    fn a_list_clicked_takes_the_arrow_keys_from_the_app() {
        let mut h = crate::Harness::new_state(
            |ui, sel: &mut crate::widgets::Selection| {
                ui.virtual_list("files", crate::widgets::ListOptions::new("Files", 10).height(200.0), sel, |ui, row| {
                    ui.label(&format!("Row {}", row.index));
                });
            },
            crate::widgets::Selection::new(),
        );
        h.click(Role::ListBoxOption, "Row 2");
        assert!(h.output().wants_keyboard, "the arrows are the list's now");
    }

    #[test]
    fn a_modal_scope_keeps_tab_within_it() {
        let mut d = Driver::new();
        let ui = |ui: &mut crate::Ui| {
            let outside = ui.button("Outside");
            let scope = ui.make_id("dialog");
            ui.ctx().memory.modal_scope = Some(scope);
            let inside = ui.focus_scope(scope, |ui| [ui.button("Yes").id, ui.button("No").id]);
            (outside.id, inside)
        };
        let (_, inside) = d.idle(ui);
        let mut seen = Vec::new();
        for _ in 0..3 {
            d.frame(UiInput { events: vec![InputEvent::Key(Key::Tab)], ..Default::default() }, ui);
            seen.push(d.ctx.focused().unwrap());
        }
        assert_eq!(seen, vec![inside[0], inside[1], inside[0]]);
    }

    #[test]
    fn ctrl_tab_leaves_focus_alone_where_ctrl_is_not_the_command_key() {
        let mut d = Driver::new();
        let ui = |ui: &mut crate::Ui| [ui.button("One").id, ui.button("Two").id];
        let ids = d.idle(ui);
        d.frame(UiInput { events: vec![InputEvent::Key(Key::Tab)], ..Default::default() }, ui);
        assert_eq!(d.ctx.focused(), Some(ids[0]));
        // (macOS: Ctrl held, Command not)
        let ctrl = Modifiers { ctrl: true, ..Default::default() };
        d.frame(UiInput { events: vec![InputEvent::Key(Key::Tab)], modifiers: ctrl, ..Default::default() }, ui);
        assert_eq!(d.ctx.focused(), Some(ids[0]), "Ctrl+Tab is the app's, not a move to the next widget");
    }

    #[test]
    fn shortcuts_are_taken_once_with_the_right_modifiers() {
        let mut d = Driver::new();
        let input = || UiInput { events: vec![InputEvent::Key(Key::S)], modifiers: Modifiers { command: true, ..Default::default() }, ..Default::default() };
        let (got, _) = d.frame(input(), |ui| (ui.ctx().consume_shortcut(Modifiers::COMMAND_SHIFT, Key::S), ui.ctx().consume_shortcut(Modifiers::COMMAND, Key::S), ui.ctx().consume_shortcut(Modifiers::COMMAND, Key::S)));
        assert_eq!(got, (false, true, false));
    }

    #[test]
    fn a_screen_reader_moves_focus() {
        use crate::access::{AccessAction, AccessRequest};
        let mut d = Driver::new();
        let b = d.idle(|ui| ui.button("Save"));
        d.frame(UiInput { events: vec![InputEvent::Access(AccessRequest { target: b.id, action: AccessAction::Focus })], ..Default::default() }, |ui| ui.button("Save"));
        assert_eq!(d.ctx.focused(), Some(b.id));
        d.frame(UiInput { events: vec![InputEvent::Access(AccessRequest { target: b.id, action: AccessAction::Blur })], ..Default::default() }, |ui| ui.button("Save"));
        assert_eq!(d.ctx.focused(), None);
    }

    #[test]
    fn a_popup_opened_inside_another_takes_clicks_over_it() {
        let mut d = Driver::new();
        let clicked = std::cell::Cell::new(false);
        let ui = |ui: &mut crate::Ui| {
            let (menu, sub) = (ui.make_id("menu"), ui.make_id("sub"));
            let menu_rect = Rect::from_min_size(vec2(10.0, 10.0), vec2(200.0, 200.0));
            let sub_rect = Rect::from_min_size(vec2(100.0, 50.0), vec2(150.0, 100.0));
            ui.popup_area(menu, menu_rect, true, |ui| {
                ui.popup_area(sub, sub_rect, true, |ui| {
                    clicked.set(clicked.get() | ui.interact(sub_rect, sub.with("item"), crate::ui::Sense::CLICK).clicked);
                    ((), sub_rect)
                });
                ((), menu_rect)
            });
            (menu, sub)
        };
        let (menu, sub) = d.idle(ui);
        let order: Vec<Id> = d.ctx.popup_rects().iter().map(|(id, _)| *id).collect();
        assert_eq!(order, [menu, sub], "the submenu is over its menu");
        d.click(vec2(120.0, 60.0), ui);
        assert!(clicked.get(), "the click on the submenu reaches it, not the menu under it");
    }

    #[test]
    fn a_screen_reader_cannot_reach_past_an_open_modal_dialog() {
        use crate::access::AccessAction;
        #[derive(Default)]
        struct App {
            open: bool,
            behind: u32,
            saved: u32,
        }
        let mut h = crate::Harness::new_state(
            |ui, s: &mut App| {
                if ui.button("Behind").clicked() {
                    s.behind += 1;
                }
                ui.add_enabled(false, |ui| ui.button("Off"));
                ui.dialog(&mut s.open, "Rename", |ui| {
                    if ui.button("Save").clicked() {
                        s.saved += 1;
                    }
                });
            },
            App { open: true, ..Default::default() },
        );
        h.steps(2);
        assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("Save"));
        h.focus(Role::Button, "Behind");
        assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("Save"), "focus stays in the dialog");
        h.press(Key::Enter);
        assert_eq!((h.state().behind, h.state().saved), (0, 1));
        h.request(Role::Button, "Behind", AccessAction::Click);
        h.step();
        assert_eq!(h.state().behind, 0, "a click asked for behind the dialog does nothing");
        // Closed: the window's widgets are reachable again, a disabled one never
        h.state_mut().open = false;
        h.steps(2);
        h.focus(Role::Button, "Off");
        assert_ne!(h.focused().map(|n| n.label).as_deref(), Some("Off"));
        h.focus(Role::Button, "Behind");
        assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("Behind"));
        h.request(Role::Button, "Behind", AccessAction::Click);
        h.step();
        assert_eq!(h.state().behind, 1);
    }

    #[test]
    fn a_screen_reader_cant_move_focus_out_of_a_modal_dialog_to_a_toast() {
        use crate::access::AccessAction;
        use crate::widgets::Toast;
        let mut h = crate::Harness::new_state(
            |ui, s: &mut (bool, String)| {
                ui.dialog(&mut s.0, "Rename", |ui| {
                    ui.text_edit(&mut s.1, "Name");
                });
                ui.show_toasts();
            },
            (true, String::new()),
        );
        h.ctx().toast(Toast::new("Saved").duration(f64::INFINITY));
        h.steps(3);
        assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("Name"));
        h.focus(Role::Button, "Dismiss");
        assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("Name"), "focus stays in the dialog");
        // Its press still reaches it
        h.request(Role::Button, "Dismiss", AccessAction::Click);
        h.step();
        assert!(h.ctx().toasts().is_empty(), "closed by a screen reader");
        assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("Name"));
    }

    #[test]
    fn a_dialog_drawn_in_a_modal_one_takes_keys_tab_and_a_screen_readers_requests() {
        use crate::access::AccessAction;
        use crate::widgets::Dialog;
        #[derive(Default)]
        struct App {
            outer: String,
            inner: String,
            pressed: u32,
        }
        let mut h = crate::Harness::new_state(
            |ui, s: &mut App| {
                let (mut open, mut inner_open) = (true, true);
                ui.dialog(&mut open, "Outer", |ui| {
                    ui.text_edit(&mut s.outer, "Outer name");
                    // (Not modal, drawn in the modal one: part of it)
                    Dialog::new("Inner").modal(false).closable(false).width(200.0).show(ui, &mut inner_open, |ui| {
                        ui.text_edit(&mut s.inner, "Inner name");
                        if ui.button("Apply").clicked() {
                            s.pressed += 1;
                        }
                    });
                });
            },
            App::default(),
        );
        h.steps(2);
        assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("Inner name"), "kept, not dropped as behind the modal one");
        h.type_text("a");
        assert_eq!(h.state().inner, "a");
        // Tab goes round both dialogs' widgets
        let mut seen = Vec::new();
        for _ in 0..4 {
            h.press(Key::Tab);
            seen.push(h.focused().map(|n| n.label).unwrap_or_default());
        }
        assert_eq!(seen, ["Apply", "Close", "Outer name", "Inner name"]);
        // A screen reader reaches it
        h.focus(Role::Button, "Apply");
        assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("Apply"));
        h.request(Role::Button, "Apply", AccessAction::Click);
        h.step();
        assert_eq!(h.state().pressed, 1);
    }

    #[test]
    fn a_pointer_or_time_that_is_not_a_number_is_none_or_the_last_time() {
        // A scroll area's scrollbar held while one frame's pointer isn't a number: it still
        // scrolls after
        for bad in [vec2(f32::NAN, f32::NAN), vec2(297.0, f32::INFINITY), vec2(f32::NEG_INFINITY, 5.0)] {
            let mut d = Driver::new();
            let mut first = 0.0f32;
            let area = |ui: &mut Ui, first: &mut f32| {
                ui.scroll_area("s", 100.0, |ui| {
                    *first = ui.label("first").rect.min.y;
                    ui.add_space(1000.0);
                    ui.label("end");
                });
            };
            let at = vec2(297.0, 5.0);
            let held = crate::input::ButtonState { down: true, pressed: false, released: false };
            d.hover(at, |ui| area(ui, &mut first));
            d.frame(UiInput { pointer: Some(at), primary: crate::input::ButtonState { down: true, pressed: true, released: false }, ..Default::default() }, |ui| area(ui, &mut first));
            d.frame(UiInput { pointer: Some(bad), primary: held, ..Default::default() }, |ui| area(ui, &mut first));
            d.frame(UiInput { pointer: Some(at), primary: crate::input::ButtonState { down: false, pressed: false, released: true }, ..Default::default() }, |ui| area(ui, &mut first));
            d.frame(UiInput { pointer: Some(vec2(100.0, 50.0)), ..Default::default() }, |ui| area(ui, &mut first));
            // (Turned one way, then the other: at either end, one of them moves it)
            let mut seen = vec![first];
            for y in [200.0, -200.0] {
                d.frame(UiInput { pointer: Some(vec2(100.0, 50.0)), wheel: vec2(0.0, y), ..Default::default() }, |ui| area(ui, &mut first));
                d.idle(|ui| area(ui, &mut first));
                seen.push(first);
            }
            assert!(seen.iter().all(|y| y.is_finite()), "{bad:?}: {seen:?}");
            assert!(seen[1] != seen[0] || seen[2] != seen[1], "{bad:?}: the wheel scrolls it: {seen:?}");
        }
        let held = crate::input::ButtonState { down: true, pressed: false, released: false };
        // The same on a popup's own surface (a slider in a dialog drawn on its own)
        let mut d = Driver::new();
        d.ctx.set_separate_popups(true);
        let mut v = 0.5f32;
        let s = |ui: &mut Ui, v: &mut f32| {
            let mut open = true;
            crate::widgets::Dialog::new("Volume").modal(false).show(ui, &mut open, |ui| ui.slider(v, 0.0..=1.0, "Level")).unwrap()
        };
        d.idle(|ui| s(ui, &mut v));
        let (r, out) = d.frame(UiInput::default(), |ui| s(ui, &mut v));
        let dialog = out.access.find(Role::Dialog, "Volume").unwrap().id;
        let popup = d.ctx.memory.popup_rects.iter().find(|(id, _)| *id == dialog).unwrap().1;
        let local = r.rect.center() - popup.min;
        d.frame(UiInput { popup_pointer: Some((dialog, local)), ..Default::default() }, |ui| s(ui, &mut v));
        d.frame(UiInput { popup_pointer: Some((dialog, local)), primary: crate::input::ButtonState { down: true, pressed: true, released: false }, ..Default::default() }, |ui| s(ui, &mut v));
        d.frame(UiInput { popup_pointer: Some((dialog, vec2(f32::NAN, 0.0))), primary: held, ..Default::default() }, |ui| s(ui, &mut v));
        assert!(v.is_finite(), "{v}");
        assert_eq!(d.ctx.input().popup_pointer, None, "no pointer on it");
        // A time that isn't a number is the last one that was
        let mut ctx = Context::new();
        for (t, want) in [(2.0, 2.0), (f64::NAN, 2.0), (f64::INFINITY, 2.0), (3.0, 3.0)] {
            ctx.begin_frame(UiInput { time: t, ..Default::default() });
            assert_eq!(ctx.input().time, want);
            ctx.end_frame();
        }
    }

    #[test]
    fn pixels_per_point_has_a_floor() {
        let mut ctx = Context::new();
        ctx.set_pixels_per_point(2.0);
        assert_eq!(ctx.pixels_per_point(), 2.0);
        ctx.set_pixels_per_point(0.0);
        assert!(ctx.pixels_per_point() >= 0.1);
    }

    #[test]
    fn fonts_put_in_the_context_draw_at_its_pixels_per_point() {
        // The texels "M" takes in the atlas, drawn by a frame of `ctx`
        let glyph_area = |ctx: &mut Context| {
            ctx.fonts.atlas_mut().take_dirty();
            ctx.run(UiInput::default(), Rect::from_min_size(vec2(0.0, 0.0), vec2(200.0, 60.0)), |ui| {
                ui.label("M");
            });
            let r = ctx.fonts.atlas_mut().take_dirty().expect("the glyph was drawn");
            (r[2] - r[0], r[3] - r[1])
        };
        let mut kept = Context::new();
        kept.set_pixels_per_point(2.0);
        let mut swapped = Context::new();
        swapped.set_pixels_per_point(2.0);
        swapped.fonts = crate::text::test_fonts();
        assert_eq!(glyph_area(&mut swapped), glyph_area(&mut kept), "drawn at 2 pixels per point, as the context says");
    }

    #[test]
    fn tab_asks_for_a_frame_to_show_the_focus_it_moved() {
        let mut h = crate::Harness::new(|ui| {
            ui.button("One");
            ui.button("Two");
        });
        assert!(!h.step().needs_repaint);
        let out = h.run(UiInput { events: vec![InputEvent::Key(Key::Tab)], ..Default::default() });
        assert!(out.needs_repaint, "its ring is drawn the next frame");
    }

    /// A UI in one narrow part of a window, its popups shown over the rest of it: a dropdown's
    /// list and a dialog are placed in the window the host gives, not in the UI's own rect.
    #[test]
    fn the_window_given_is_said_back_and_one_that_isnt_a_rect_is_none() {
        let mut ctx = Context::new();
        assert_eq!(ctx.host_window_rect(), None);
        let window = Rect::from_min_size(vec2(-200.0, -40.0), vec2(1200.0, 800.0));
        ctx.set_window_rect(Some(window));
        assert_eq!(ctx.host_window_rect(), Some(window));
        ctx.set_window_rect(Some(Rect::from_min_size(vec2(0.0, f32::NAN), vec2(10.0, 10.0))));
        assert_eq!(ctx.host_window_rect(), None);
    }

    #[test]
    fn popups_are_placed_in_the_window_the_host_gives() {
        const OPTIONS: [&str; 12] = ["A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L"];
        let placed = |window: Option<Rect>| {
            let mut h = crate::Harness::new_state(
                |ui, (i, open): &mut (usize, bool)| {
                    ui.combo("Quality", i, &OPTIONS);
                    if ui.button("Open").clicked() {
                        *open = true;
                    }
                    crate::widgets::Dialog::new("Settings").show(ui, open, |ui| ui.label("Here"));
                },
                (0, false),
            );
            h.ctx().set_separate_popups(true);
            h.ctx().set_window_rect(window);
            h.set_size(vec2(120.0, 80.0));
            h.click(Role::ComboBox, "Quality");
            let list = h.get(Role::ListBox, "Quality").id;
            let list = h.popup(list).rect;
            h.run(UiInput { events: vec![InputEvent::Key(Key::Escape)], ..Default::default() });
            h.click(Role::Button, "Open");
            let dialog = h.get(Role::Dialog, "Settings").id;
            (list, h.popup(dialog).rect)
        };
        let (list, dialog) = placed(None);
        assert!(list.max.y <= 80.5, "in the UI's own rect: {list:?}");
        assert!(dialog.center().x < 120.0, "{dialog:?}");
        let window = Rect::from_min_size(vec2(-200.0, -100.0), vec2(800.0, 600.0));
        let (list, dialog) = placed(Some(window));
        assert!(list.max.y > 80.5 && list.max.y <= window.max.y, "down into the window: {list:?}");
        assert!((dialog.center() - window.center()).length() < 1.0, "centred over the window: {dialog:?}");
    }

    #[test]
    fn the_last_popup_closed_is_no_longer_listed() {
        let mut h = crate::Harness::new_state(
            |ui, i: &mut usize| {
                ui.combo("Quality", i, &["Low", "High"]);
            },
            0,
        );
        h.click(Role::ComboBox, "Quality");
        let list = h.get(Role::ListBox, "Quality").id;
        assert_eq!(h.ctx().popup_rects().len(), 1);
        assert!(h.ctx().popup_to_frame(list, vec2(1.0, 1.0)).is_some());
        // Escape closes it: the frame that does draws no popup
        h.run(UiInput { events: vec![InputEvent::Key(Key::Escape)], ..Default::default() });
        assert!(h.output().popups.is_empty());
        assert!(h.ctx().popup_rects().is_empty());
        assert_eq!(h.ctx().popup_to_frame(list, vec2(1.0, 1.0)), None);
    }

    #[derive(Default)]
    struct Shown {
        show: bool,
        name: String,
        level: f32,
    }

    fn shown(ui: &mut Ui, s: &mut Shown) {
        if s.show {
            ui.collapsing("More", false, |ui| ui.label("Inside"));
            ui.text_edit(&mut s.name, "Name");
            ui.slider(&mut s.level, 0.0..=1.0, "Level");
        }
        ui.button("Always");
    }

    #[test]
    fn state_of_widgets_not_drawn_for_a_while_is_dropped_but_kept_kinds_stay() {
        let mut h = crate::Harness::new_state(shown, Shown { show: true, ..Default::default() });
        h.ctx().memory.forget_after = 8;
        h.click(Role::Button, "More");
        h.focus(Role::TextInput, "Name");
        h.type_text("ab");
        let (more, name) = (h.get(Role::Button, "More").id, h.get(Role::TextInput, "Name").id);
        assert!(h.ctx().memory.data.contains_key(&name));
        // Drawn all along: kept, however long
        h.steps(40);
        assert!(h.ctx().memory.data.contains_key(&name), "a field drawn keeps its state");
        h.state_mut().show = false;
        h.steps(40);
        assert!(!h.ctx().memory.data.contains_key(&name), "a field hidden a while forgets its caret and undo");
        assert!(h.ctx().memory.data.contains_key(&more), "a section's open state is kept");
        assert!(h.ctx().memory.data.len() == h.ctx().memory.data_seen.len());
        h.state_mut().show = true;
        h.step();
        h.get_label("Inside");
    }

    #[test]
    fn widgets_given_context_menus_and_labels_at_rest_keep_nothing() {
        let rows = |n: usize| {
            let mut h = crate::Harness::new(move |ui| {
                for i in 0..n {
                    ui.push_id(i, |ui| {
                        let r = ui.button("Row");
                        ui.context_menu(&r, |ui| ui.menu_item("Open"));
                        ui.rich_label(&crate::RichText::new().text("A label"));
                    });
                }
            });
            h.steps(3);
            h.ctx().memory.data.len()
        };
        assert_eq!(rows(3), rows(60), "no state for each row");
    }

    #[test]
    fn a_modal_dialog_open_on_a_frame_with_input_asks_for_another() {
        let mut h = crate::Harness::new_state(
            |ui, open: &mut bool| {
                ui.dialog(open, "Ask", |ui| ui.button("OK"));
            },
            true,
        );
        // (Once it has grown in)
        h.steps((crate::widgets::animate::ENTER * 60.0) as usize + 2);
        assert!(!h.step().needs_repaint, "idle");
        assert!(h.run(UiInput { events: vec![InputEvent::Key(Key::A)], ..Default::default() }).needs_repaint);
    }

    #[test]
    fn a_dropdown_whose_widget_is_no_longer_drawn_closes() {
        let mut h = crate::Harness::new_state(
            |ui, s: &mut (usize, bool)| {
                if s.1 {
                    ui.combo("Quality", &mut s.0, &["Low", "High"]);
                }
            },
            (0, true),
        );
        h.click(Role::ComboBox, "Quality");
        assert!(h.query(Role::ListBox, "Quality").is_some());
        h.state_mut().1 = false;
        h.step();
        h.state_mut().1 = true;
        h.step();
        assert!(h.query(Role::ListBox, "Quality").is_none(), "it doesn't pop up again");
        assert_eq!(h.get(Role::ComboBox, "Quality").expanded, Some(false));
    }

    #[test]
    fn an_id_placed_twice_does_not_trap_tab() {
        // (Two sections with one title: the app's mistake, which gives them one id)
        let mut h = crate::Harness::new(|ui| {
            ui.button("First");
            ui.collapsing("Same", false, |ui| ui.label("A"));
            ui.button("Middle");
            ui.collapsing("Same", false, |ui| ui.label("B"));
            ui.button("End");
        });
        h.step();
        let mut seen = Vec::new();
        for _ in 0..5 {
            h.press(Key::Tab);
            seen.push(h.focused().map(|n| n.label).unwrap_or_default());
        }
        assert_eq!(seen, ["First", "Same", "Middle", "End", "First"]);
    }

    /// Sections, scroll areas and splits with ids made from data (`n`, changing), and one of
    /// each the user changed.
    #[derive(Default)]
    struct FromData {
        show: bool,
        n: usize,
    }

    fn from_data(ui: &mut Ui, s: &mut FromData) {
        if !s.show {
            return;
        }
        let n = s.n;
        ui.collapsing("Kept", false, |ui| ui.label("In it"));
        ui.split("moved", crate::widgets::SplitOptions::horizontal("Moved", 100.0).height(40.0), |ui| ui.label("L"), |ui| ui.label("R"));
        ui.collapsing(&format!("Changes ({n})"), false, |ui| ui.label("Changed"));
        ui.scroll_area(("preview", n), 40.0, |ui| ui.label("Preview"));
        ui.split(("pane", n), crate::widgets::SplitOptions::horizontal("Pane", 100.0).height(40.0), |ui| ui.label("A"), |ui| ui.label("B"));
    }

    #[test]
    fn kept_state_holding_only_its_widgets_defaults_is_dropped_once_not_drawn() {
        let mut h = crate::Harness::new_state(from_data, FromData { show: true, n: 0 });
        h.ctx().memory.forget_after = 8;
        h.click(Role::Button, "Kept");
        h.drag(Role::Splitter, "Moved", vec2(30.0, 0.0));
        for n in 1..30 {
            h.state_mut().n = n;
            h.step();
        }
        h.state_mut().show = false;
        h.steps(40);
        let at_rest = h.ctx().memory.data.values().filter(|v| crate::widgets::at_rest(&***v)).count();
        assert_eq!(at_rest, 0, "no section, scroll area or split at its start is kept");
        assert_eq!(h.ctx().open_sections().len(), 1, "the section opened is");
        assert_eq!(h.ctx().saved_sizes().len(), 1, "and the split moved");
        h.state_mut().show = true;
        h.step();
        h.get_label("In it");
        assert_eq!(h.get(Role::Splitter, "Moved").numeric.unwrap().value, 130.0);
    }

    #[test]
    fn a_heading_font_not_found_is_looked_for_again_once_fonts_are_added() {
        let mut h = crate::harness::Harness::new(|ui| {
            ui.heading("漢字");
        });
        // Only the app's fonts, so the machine's can't answer
        h.ctx().fonts.set_system_fonts(false);
        h.ctx().theme.heading_family = &["Noto Sans CJK JP", "serif"];
        h.step();
        assert_eq!(h.ctx().theme.heading_font, None, "not there yet");
        let cjk = h.ctx().fonts.add_font(include_bytes!("../tests/fonts/NotoSansCJK-test.otf")).unwrap();
        h.step();
        assert_eq!(h.ctx().theme.heading_font, Some(cjk));
    }

    #[test]
    fn a_heading_font_found_is_looked_for_again_once_an_earlier_choice_is_added() {
        let mut h = crate::harness::Harness::new(|ui| {
            ui.heading("漢字");
        });
        h.ctx().fonts.set_system_fonts(false);
        // The CJK font first, then the bundled Noto Sans
        h.ctx().theme.heading_family = &["Noto Sans CJK JP", "Noto Sans"];
        h.step();
        assert_eq!(h.ctx().theme.heading_font, Some(crate::text::FontId::DEFAULT), "the later choice, for now");
        let cjk = h.ctx().fonts.add_font(include_bytes!("../tests/fonts/NotoSansCJK-test.otf")).unwrap();
        h.step();
        assert_eq!(h.ctx().theme.heading_font, Some(cjk), "the first choice, once it's there");
        // A heading font the app sets itself is kept, whatever fonts change
        h.ctx().theme.heading_font = Some(crate::text::FontId::DEFAULT);
        h.ctx().fonts.add_font(include_bytes!("../tests/fonts/NotoSansCJK-test.otf")).unwrap();
        h.step();
        assert_eq!(h.ctx().theme.heading_font, Some(crate::text::FontId::DEFAULT));
    }

    #[test]
    fn a_heading_font_is_looked_for_again_in_fonts_put_in_place_of_the_context_s() {
        let mut h = crate::harness::Harness::new(|ui| {
            ui.heading("漢字");
        });
        h.ctx().fonts.set_system_fonts(false);
        h.ctx().theme.heading_family = &["Noto Sans CJK JP"];
        let cjk = h.ctx().fonts.add_font(include_bytes!("../tests/fonts/NotoSansCJK-test.otf")).unwrap();
        h.step();
        assert_eq!(h.ctx().theme.heading_font, Some(cjk));
        // Other fonts, changed as often (the harness turns the system's off too), whose second
        // font is another family: the heading font isn't among them
        let mut other = crate::text::test_fonts();
        other.set_system_fonts(false);
        other.set_system_fonts(false);
        assert_eq!(other.add_font(crate::text::DEFAULT_FONT).unwrap(), cjk, "the same FontId, another family");
        h.ctx().fonts = other;
        h.step();
        assert_eq!(h.ctx().theme.heading_font, None);
    }

    #[test]
    fn a_frame_takes_one_key_and_holds_the_rest_for_the_frames_after() {
        use crate::input::ButtonState;
        let mut ctx = Context::new();
        let keys = |ks: &[Key]| ks.iter().map(|&k| InputEvent::Key(k)).collect::<Vec<_>>();
        let rect = Rect::from_min_size(Vec2::ZERO, vec2(100.0, 100.0));
        let mut seen = Vec::new();
        let frame = |ctx: &mut Context, input: UiInput, seen: &mut Vec<(Vec<InputEvent>, bool, bool)>| {
            let out = ctx.run(input, rect, |ui| seen.push((ui.ctx().input().events.clone(), ui.ctx().input().primary.pressed, ui.ctx().input().modifiers.shift)));
            (out.needs_repaint, ctx.has_held_input())
        };
        // A key a frame, its own text with it, and a frame ending at Tab; the press given with
        // them a frame of its own before them, all with the modifiers given
        let mut first = keys(&[Key::A]);
        first.push(InputEvent::Text("a".into()));
        first.extend(keys(&[Key::Tab, Key::Escape]));
        let pressed = ButtonState { down: true, pressed: true, released: false };
        assert_eq!(frame(&mut ctx, UiInput { events: first, primary: pressed, modifiers: Modifiers::SHIFT, ..Default::default() }, &mut seen), (true, true), "drawn again for what's held");
        // Held keys come before newer ones, with the modifiers they were given with
        assert_eq!(frame(&mut ctx, UiInput { events: keys(&[Key::Down]), ..Default::default() }, &mut seen), (true, true));
        assert_eq!(frame(&mut ctx, UiInput::default(), &mut seen), (true, true));
        assert_eq!(frame(&mut ctx, UiInput::default(), &mut seen), (true, true));
        assert_eq!(frame(&mut ctx, UiInput::default(), &mut seen), (false, false), "none held");
        assert_eq!(seen, [
            (vec![], true, true),
            (vec![InputEvent::Key(Key::A), InputEvent::Text("a".into())], false, true),
            (keys(&[Key::Tab]), false, true),
            (keys(&[Key::Escape]), false, true),
            (keys(&[Key::Down]), false, false),
        ]);
    }

    /// Buttons A and B, a press of each logged.
    fn two_buttons(ui: &mut Ui, log: &mut Vec<&'static str>) {
        if ui.button("A").clicked() {
            log.push("a");
        }
        if ui.button("B").clicked() {
            log.push("b");
        }
    }

    #[test]
    fn keys_after_tab_in_one_frame_are_for_the_widget_tab_moves_to() {
        // (Tab moves focus as its frame ends: keys after it in the same frame went to the
        // widget it left)
        let run = |together: bool| {
            let mut h = crate::Harness::new_state(two_buttons, Vec::new());
            h.press(Key::Tab);
            let keys = vec![InputEvent::Key(Key::Tab), InputEvent::Key(Key::Enter)];
            if together {
                h.events(keys, Modifiers::NONE);
            } else {
                for k in keys {
                    h.events(vec![k], Modifiers::NONE);
                }
            }
            h.steps(2);
            h.state().clone()
        };
        assert_eq!(run(false), ["b"]);
        assert_eq!(run(true), ["b"], "in one frame as one frame each");
    }

    /// Everything the keys can change in `keys_given_together_act_as_one_frame_each`'s widgets.
    #[derive(Default)]
    struct Keyed {
        log: Vec<String>,
        text: String,
        ed: Option<crate::widgets::CodeEditor>,
        v: f32,
        w: f32,
        pick: usize,
        wrap: bool,
        sel: crate::widgets::Selection,
        sort: Option<crate::widgets::TableSort>,
        tab: usize,
        tree: Option<usize>,
        split: f32,
        open: bool,
    }

    impl Keyed {
        /// What the keys did, to compare.
        fn seen(&self) -> String {
            let ed = self.ed.as_ref().map(|e| e.text());
            let sel: Vec<usize> = (0..60).filter(|&i| self.sel.is_selected(i)).collect();
            format!("{:?} {:?} {ed:?} {} {} {} {} {sel:?} {:?} {:?} {} {:?} {} {}", self.log, self.text, self.v, self.w, self.pick, self.wrap, self.sel.cursor(), self.sort, self.tab, self.tree, self.split, self.open)
        }

        fn note(&mut self, what: impl Into<String>) {
            self.log.push(what.into());
        }
    }

    /// The widget `name` between buttons Before and After.
    fn keyed(name: &'static str) -> impl FnMut(&mut Ui, &mut Keyed) {
        use crate::widgets::{Column, ListOptions, SplitOptions, TabBarOptions};
        move |ui, s| {
            if ui.button("Before").clicked() {
                s.note("before");
            }
            match name {
                "buttons" => {
                    for b in ["One", "Two", "Three"] {
                        if ui.button(b).clicked() {
                            s.note(b);
                        }
                    }
                }
                "links" | "rich text" => {
                    let rich = crate::RichText::new().text("See ").link("the docs", "docs").text(" or ").bold("bold ").link("the guide", "guide");
                    let r = ui.rich_label(&rich);
                    if let Some(l) = r.clicked_link {
                        s.note(l);
                    }
                    if name == "rich text" {
                        s.note(format!("{:?}", r.selection));
                        s.log.dedup();
                    }
                }
                "text field" => {
                    ui.text_edit(&mut s.text, "Name");
                }
                "code editor" => {
                    if let Some(ed) = s.ed.as_mut() {
                        ui.code_editor(ed);
                    }
                }
                "slider" => {
                    ui.slider(&mut s.v, 0.0..=100.0, "Level");
                }
                "drag value" => {
                    ui.drag_value(&mut s.w, 1.0, Some(0.0..=100.0), "Amount");
                }
                "combo" => {
                    ui.combo("Pick", &mut s.pick, &["A", "B", "C", "D"]);
                }
                "menu" => {
                    let r = ui.button("Doc");
                    let mut chose = None;
                    ui.context_menu(&r, |ui| {
                        if ui.menu_item("Cut").clicked() {
                            chose = Some("cut");
                        }
                        ui.submenu("More", |ui| {
                            if ui.menu_item("Paste").clicked() {
                                chose = Some("paste");
                            }
                        });
                        ui.menu_check(&mut s.wrap, "Wrap");
                    });
                    if let Some(c) = chose {
                        s.note(c);
                    }
                }
                "menu bar" => {
                    let mut chose = None;
                    ui.menu_bar(|ui| {
                        ui.menu("File", |ui| {
                            if ui.menu_item("New").clicked() {
                                chose = Some("new");
                            }
                            ui.submenu("Recent", |ui| {
                                if ui.menu_item("One.txt").clicked() {
                                    chose = Some("one");
                                }
                            });
                        });
                        ui.menu("View", |ui| {
                            ui.menu_check(&mut s.wrap, "Wrap");
                        });
                    });
                    if let Some(c) = chose {
                        s.note(c);
                    }
                }
                "tree" => {
                    let mut ids = Vec::new();
                    let sel = s.tree;
                    let r = ui.tree("t", "Files", |ui| {
                        ids.push(ui.tree_node("a", "Alpha", sel == Some(0), true, false, |ui| {
                            ui.tree_node("a1", "Alpha one", false, false, false, |_| {});
                        }).id);
                        ids.push(ui.tree_node("b", "Beta", sel == Some(1), false, false, |_| {}).id);
                        ids.push(ui.tree_node("c", "Gamma", sel == Some(2), false, false, |_| {}).id);
                    });
                    if let Some(i) = r.selected.and_then(|id| ids.iter().position(|&x| x == id)) {
                        s.tree = Some(i);
                    }
                    if let Some(a) = r.activated {
                        s.note(format!("activated {:?}", ids.iter().position(|&x| x == a)));
                    }
                }
                "list" => {
                    let r = ui.virtual_list("l", ListOptions::new("Rows", 60).height(100.0), &mut s.sel, |ui, row| {
                        ui.label(&format!("Row {}", row.index));
                    });
                    if let Some(a) = r.activated {
                        s.note(format!("activated {a}"));
                    }
                    if let Some(m) = r.context_menu {
                        s.note(format!("menu {m}"));
                    }
                }
                "table" => {
                    let cols = [Column::new("n", "Name", 80.0), Column::new("s", "Size", 60.0)];
                    let r = ui.table("t", ListOptions::new("Files", 60).height(100.0), &cols, &mut s.sort, &mut s.sel, |ui, c| {
                        ui.label(&format!("{} {}", c.row, c.column));
                    });
                    if let Some(a) = r.list.activated {
                        s.note(format!("activated {a}"));
                    }
                }
                "tab bar" => {
                    ui.tab_bar("tabs", &mut s.tab, &["One", "Two", "Three"], TabBarOptions::default());
                }
                "split" => {
                    s.split = ui.split("s", SplitOptions::horizontal("Panes", 200.0).height(80.0), |_| {}, |_| {}).size;
                }
                "dialog" => {
                    let mut chose = None;
                    ui.dialog(&mut s.open, "Sure?", |ui| {
                        ui.text_edit(&mut s.text, "Name");
                        ui.combo("Pick", &mut s.pick, &["A", "B", "C"]);
                        if ui.button("OK").clicked() {
                            chose = Some("ok");
                        }
                    });
                    if chose.is_some() {
                        s.open = false;
                        s.note("ok");
                    }
                }
                _ => unreachable!("{name}"),
            }
            if ui.button("After").clicked() {
                s.note("after");
            }
        }
    }

    #[test]
    fn keys_given_together_act_as_one_frame_each_in_every_widget() {
        use crate::Harness;
        // What a token presses: a key, with the character it types
        type Press = (Key, Option<&'static str>);
        let nav: &[Key] = &[Key::Tab, Key::Enter, Key::Space, Key::Escape, Key::Up, Key::Down, Key::Left, Key::Right, Key::Home, Key::End];
        let typing: &[Press] = &[(Key::A, Some("a")), (Key::B, Some("b")), (Key::Backspace, None), (Key::Delete, None)];
        let paging: &[Key] = &[Key::PageUp, Key::PageDown, Key::ContextMenu];
        // Each widget that takes keys, what of it has focus, how focus reaches it, and the keys it
        // takes beyond `nav`
        type Setup = fn(&mut Harness<Keyed>);
        let cases: &[(&str, &str, Setup, &[Press])] = &[
            ("buttons", "One", |h| { h.press(Key::Tab).press(Key::Tab); }, &[]),
            ("links", "the docs", |h| { h.press(Key::Tab).press(Key::Tab); }, &[]),
            ("rich text", "the guide", |h| { h.press(Key::Tab).press(Key::Tab).press(Key::Tab); }, &[]),
            ("text field", "Name", |h| { h.click(Role::TextInput, "Name"); }, typing),
            ("code editor", "code", |h| { h.click(Role::Code, "code"); }, typing),
            ("slider", "Level", |h| { h.press(Key::Tab).press(Key::Tab); }, &[]),
            ("drag value", "Amount", |h| { h.press(Key::Tab).press(Key::Tab); }, &[(Key::Num1, Some("1"))]),
            ("combo", "Pick", |h| { h.press(Key::Tab).press(Key::Tab); }, &[]),
            ("menu", "Cut", |h| { h.press(Key::Tab).press(Key::Tab).shortcut(Modifiers::SHIFT, Key::F10); }, &[]),
            ("menu bar", "File", |h| { h.press(Key::Tab).press(Key::F10); }, &[(Key::F10, None)]),
            ("tree", "Files", |h| { h.press(Key::Tab).press(Key::Tab); }, &[]),
            ("list", "Rows", |h| { h.click_label("Row 2"); }, &[]),
            ("table", "", |h| { h.click_label("2 0"); }, &[]),
            ("tab bar", "One", |h| { h.press(Key::Tab).press(Key::Tab); }, &[(Key::Delete, None)]),
            ("split", "Panes", |h| { h.press(Key::Tab).press(Key::Tab); }, &[]),
            ("dialog", "Name", |h| { h.state_mut().open = true; h.steps(2); }, &[(Key::A, Some("a"))]),
        ];
        // (A fixed sequence of numbers: the same keys every run)
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = move |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        for &(name, on, setup, extra) in cases {
            let mut keys: Vec<Press> = nav.iter().map(|&k| (k, None)).chain(extra.iter().copied()).collect();
            if matches!(name, "list" | "table") {
                keys.extend(paging.iter().map(|&k| (k, None)));
            }
            for _ in 0..24 {
                let presses: Vec<Press> = (0..2 + next(3)).map(|_| keys[next(keys.len())]).collect();
                let events = |p: &Press| {
                    let mut e = vec![InputEvent::Key(p.0)];
                    e.extend(p.1.map(|t| InputEvent::Text(t.into())));
                    e
                };
                let run = |together: bool| {
                    let mut state = Keyed::default();
                    if name == "code editor" {
                        let mut ed = crate::widgets::CodeEditor::new("fn main() {\n    go();\n}\n");
                        ed.label = "code".into();
                        state.ed = Some(ed);
                    }
                    let mut h = Harness::new_state(keyed(name), state);
                    h.steps(2);
                    setup(&mut h);
                    assert_eq!(h.focused().map(|n| n.label).as_deref(), Some(on), "{name}: focus on it");
                    let before = h.state().seen();
                    if together {
                        h.events(presses.iter().flat_map(events).collect(), Modifiers::NONE);
                    } else {
                        for p in &presses {
                            h.events(events(p), Modifiers::NONE);
                        }
                    }
                    // (Keys after one that opens or closes something wait for it to be drawn)
                    h.steps(6);
                    let menus: Vec<String> = [Role::Menu, Role::ListBox].iter().flat_map(|&r| h.all(r)).map(|n| n.label).collect();
                    (before, h.state().seen(), h.focused().map(|n| n.label), menus)
                };
                assert_eq!(run(true), run(false), "{name}: {presses:?} in one frame as one frame each");
            }
        }
    }

    const PRESS: ButtonState = ButtonState { down: true, pressed: true, released: false };
    const LET_GO: ButtonState = ButtonState { down: false, pressed: false, released: true };
    const CLICK: ButtonState = ButtonState { down: false, pressed: true, released: true };

    /// Buttons A and B, two fields, and a log of clicks with Shift held or not.
    #[derive(Default)]
    struct Clicks {
        log: Vec<String>,
        one: String,
        two: String,
    }

    fn clicks(ui: &mut Ui, s: &mut Clicks) {
        for b in ["A", "B"] {
            if ui.button(b).clicked() {
                let shift = if ui.modifiers().shift { " shift" } else { "" };
                s.log.push(format!("{b}{shift}"));
            }
        }
        ui.text_edit(&mut s.one, "One");
        ui.text_edit(&mut s.two, "Two");
    }

    fn focused_label(h: &crate::Harness<Clicks>) -> String {
        h.focused().map(|n| n.label).unwrap_or_default()
    }

    #[test]
    fn a_click_given_with_keys_runs_in_a_frame_of_its_own_before_them() {
        use crate::Harness;
        // Focus on A, then a click on B and Enter, in one input or one after the other
        let run = |together: bool, click: &[ButtonState]| {
            let mut h = Harness::new_state(clicks, Clicks::default());
            h.press(Key::Tab);
            assert_eq!(focused_label(&h), "A");
            let p = h.get(Role::Button, "B").rect.center();
            let (last, before) = click.split_last().unwrap();
            for &b in before {
                h.run(UiInput { pointer: Some(p), primary: b, ..Default::default() });
            }
            let enter = vec![InputEvent::Key(Key::Enter)];
            if together {
                h.run(UiInput { pointer: Some(p), primary: *last, events: enter, ..Default::default() });
            } else {
                h.run(UiInput { pointer: Some(p), primary: *last, ..Default::default() });
                h.run(UiInput { pointer: Some(p), events: enter, ..Default::default() });
            }
            h.steps(3);
            (h.state().log.clone(), focused_label(&h))
        };
        for click in [&[CLICK][..], &[PRESS, LET_GO][..]] {
            // (A click doesn't focus a button: Enter is A's, as focus moved off it)
            assert_eq!(run(false, click), (vec!["B".to_string()], String::new()));
            assert_eq!(run(true, click), run(false, click), "{click:?} with Enter");
        }
    }

    #[test]
    fn keys_held_from_frames_before_run_before_a_newer_click_with_its_own_modifiers() {
        use crate::Harness;
        // Two keys in a frame (one held), then a Shift-click on B
        let mut h = Harness::new_state(clicks, Clicks::default());
        h.press(Key::Tab);
        let b = h.get(Role::Button, "B").rect.center();
        h.run(UiInput { events: vec![InputEvent::Key(Key::Down), InputEvent::Key(Key::Down)], ..Default::default() });
        assert!(h.ctx().has_held_input());
        h.run(UiInput { pointer: Some(b), primary: CLICK, modifiers: Modifiers::SHIFT, ..Default::default() });
        h.steps(3);
        assert_eq!(h.state().log, vec!["B shift"], "the click has the Shift it was given with");
        // A letter and Tab typed in field One (Tab held), then a click on One: Tab moves on to
        // Two before the click brings focus back
        let mut h = Harness::new_state(clicks, Clicks::default());
        h.click(Role::TextInput, "One");
        let one = h.get(Role::TextInput, "One").rect.center();
        h.run(UiInput { events: vec![InputEvent::Key(Key::A), InputEvent::Text("a".into()), InputEvent::Key(Key::Tab)], ..Default::default() });
        h.run(UiInput { pointer: Some(one), primary: CLICK, ..Default::default() });
        h.steps(3);
        assert_eq!(focused_label(&h), "One", "the held Tab ran first");
        assert_eq!(h.state().one, "a");
        // The wheel turned with a key held: still turned once, where it was
        let mut h = Harness::new_state(clicks, Clicks::default());
        h.run(UiInput { events: vec![InputEvent::Key(Key::Down), InputEvent::Key(Key::Down)], ..Default::default() });
        h.run(UiInput { pointer: Some(b), wheel: vec2(0.0, 30.0), ..Default::default() });
        let mut wheels = vec![(h.ctx().input.wheel, h.ctx().input.pointer)];
        for _ in 0..4 {
            h.step();
            wheels.push((h.ctx().input.wheel, h.ctx().input.pointer));
        }
        let turned: Vec<_> = wheels.iter().filter(|(w, _)| *w != Vec2::ZERO).collect();
        assert_eq!(turned, vec![&(vec2(0.0, 30.0), Some(b))], "{wheels:?}");
    }

    #[test]
    fn images_loaded_go_out_with_every_frame_until_freed() {
        let mut ctx = Context::new();
        assert_eq!(ctx.load_image(2, 2, vec![0; 15]), None, "too few bytes");
        assert_eq!(ctx.load_image(0, 2, Vec::new()), None, "no pixels");
        // (2026-12-03: the byte count overflowed, and wrapped round to fit an empty buffer)
        assert_eq!(ctx.load_image(1 << 31, 1 << 31, Vec::new()), None);
        assert_eq!(ctx.load_image(u32::MAX, u32::MAX, Vec::new()), None);
        let a = ctx.load_image(1, 1, vec![1, 2, 3, 4]).unwrap();
        let b = ctx.load_image(1, 1, vec![5, 6, 7, 8]).unwrap();
        assert!(a != b && a.0 >= LOADED_IMAGE_IDS && b.0 >= LOADED_IMAGE_IDS);
        let screen = Rect::from_min_size(Vec2::ZERO, crate::geom::vec2(10.0, 10.0));
        let out = ctx.run(UiInput::default(), screen, |_| {});
        assert_eq!(out.images.keys().copied().collect::<Vec<_>>(), vec![a.0, b.0]);
        assert_eq!(out.images[&b.0].rgba, vec![5, 6, 7, 8]);
        ctx.free_image(a);
        let out = ctx.run(UiInput::default(), screen, |_| {});
        assert_eq!(out.images.keys().copied().collect::<Vec<_>>(), vec![b.0]);
    }

    /// An owner of images dropped where no frame is drawn frees them through the freer it kept: gone with the next
    /// frame, and never another context's image of the same id.
    #[test]
    fn images_let_go_of_outside_a_frame_go_with_the_next() {
        let (mut ctx, mut other) = (Context::new(), Context::new());
        let a = ctx.load_image(1, 1, vec![1, 2, 3, 4]).unwrap();
        let b = ctx.load_image(1, 1, vec![5, 6, 7, 8]).unwrap();
        let theirs = other.load_image(1, 1, vec![0; 4]).unwrap();
        assert_eq!(theirs, a, "the same id in another context");
        let freer = ctx.image_freer();
        freer.free(a);
        freer.free(a);
        let screen = Rect::from_min_size(Vec2::ZERO, crate::geom::vec2(10.0, 10.0));
        let out = ctx.run(UiInput::default(), screen, |_| {});
        assert_eq!(out.images.keys().copied().collect::<Vec<_>>(), vec![b.0]);
        let out = other.run(UiInput::default(), screen, |_| {});
        assert_eq!(out.images.keys().copied().collect::<Vec<_>>(), vec![theirs.0], "another context's kept");
    }

    /// A drag source A and a drop target below it, logging what's dropped.
    #[derive(Default)]
    struct Drops {
        dropped: Vec<u32>,
    }

    fn drops(ui: &mut Ui, s: &mut Drops) {
        let r = ui.button("Drag me");
        ui.drag_source(&r, 7u32);
        let (_, rect) = ui.frame(ui.theme().group_bg, 6.0, |ui| {
            ui.label("Target");
            ui.allocate(vec2(200.0, 80.0));
        });
        if let Some(v) = ui.drop_target::<u32>(rect) {
            s.dropped.push(v);
        }
    }

    #[test]
    fn a_release_given_after_held_keys_runs_after_them_so_a_held_escape_cancels_the_drag() {
        use crate::Harness;
        let run = |escape: bool| {
            let mut h = Harness::new_state(drops, Drops::default());
            let from = h.get(Role::Button, "Drag me").rect.center();
            let to = h.get(Role::Label, "Target").rect.center() + vec2(0.0, 30.0);
            let down = ButtonState { down: true, pressed: false, released: false };
            h.run(UiInput { pointer: Some(from), primary: PRESS, ..Default::default() });
            for k in 1..=4 {
                h.run(UiInput { pointer: Some(from + (to - from) * (k as f32 / 4.0)), primary: down, ..Default::default() });
            }
            // Three keys at once, two held, the last Escape
            let mut keys = vec![InputEvent::Key(Key::A), InputEvent::Key(Key::B)];
            if escape {
                keys.push(InputEvent::Key(Key::Escape));
            }
            h.run(UiInput { pointer: Some(to), primary: down, events: keys, ..Default::default() });
            h.run(UiInput { pointer: Some(to), primary: LET_GO, ..Default::default() });
            h.steps(4);
            h.state().dropped.clone()
        };
        assert_eq!(run(false), vec![7], "dropped");
        assert_eq!(run(true), Vec::<u32>::new(), "the held Escape cancelled it before the release");
    }

    #[test]
    fn a_key_given_frame_after_frame_faster_than_frames_run_stops_soon_after() {
        use crate::Harness;
        // A host giving every press it sees, repeats included (marked as such, `key_repeats`):
        // two Backspaces a frame, the first one pressed and the rest repeats
        let mut h = Harness::new_state(clicks, Clicks { one: "x".repeat(600), ..Default::default() });
        h.click(Role::TextInput, "One");
        h.press(Key::End);
        for i in 0..200 {
            let key_repeats = if i == 0 { vec![1] } else { vec![0, 1] };
            h.run(UiInput { events: vec![InputEvent::Key(Key::Backspace), InputEvent::Key(Key::Backspace)], key_repeats, ..Default::default() });
        }
        let at_release = h.state().one.len();
        h.steps(400);
        assert!(at_release - h.state().one.len() <= 1, "{} deleted after it was let go", at_release - h.state().one.len());
        assert!(!h.ctx().has_held_input());
        // Keys that aren't one held repeating are all typed
        let mut h = Harness::new_state(clicks, Clicks::default());
        h.click(Role::TextInput, "One");
        let typed = |k: Key, t: &str| [InputEvent::Key(k), InputEvent::Text(t.into())];
        for _ in 0..3 {
            h.run(UiInput { events: [typed(Key::A, "a"), typed(Key::B, "b")].concat(), ..Default::default() });
        }
        h.steps(4);
        assert_eq!(h.state().one, "ababab");
    }

    /// What an "Open" button saw in each frame of `frames` (clicked, double clicked, secondary
    /// clicked, and the buttons pressed as the frame saw them), and more frames 0.01 s apart
    /// while input is held.
    fn open_clicks(frames: Vec<UiInput>) -> Vec<(bool, bool, bool, bool, bool)> {
        let rect = Rect::from_min_size(Vec2::ZERO, vec2(300.0, 100.0));
        let mut ctx = Context::new();
        let mut seen = Vec::new();
        let mut frame = |ctx: &mut Context, i: UiInput| {
            ctx.run(i, rect, |ui| {
                let r = ui.button("Open");
                let input = ui.ctx().input();
                seen.push((r.clicked(), r.double_clicked, r.secondary_clicked, input.primary.pressed, input.secondary.pressed));
            });
        };
        let last = frames.last().map_or(UiInput::default(), |i| i.clone_state());
        for i in frames {
            frame(&mut ctx, i);
        }
        let held = |b: ButtonState| ButtonState { down: b.down, ..Default::default() };
        let mut t = last.time;
        while ctx.has_held_input() {
            t += 0.01;
            frame(&mut ctx, UiInput { pointer: last.pointer, primary: held(last.primary), secondary: held(last.secondary), time: t, ..Default::default() });
        }
        seen
    }

    /// A host building each frame's buttons as they change (`ButtonState::change`) may give a
    /// button let go and pressed again in one frame, or both buttons changed, or a click and
    /// the wheel: with nothing held they're split into frames as an adapter's queue splits
    /// them, so a fast double click is a click and then a double click, and each button's
    /// click is seen.
    #[test]
    fn a_button_let_go_and_pressed_again_within_a_frame_is_a_click_then_a_press() {
        let p = Some(vec2(10.0, 10.0));
        let mut b = ButtonState::default();
        let mut frames = Vec::new();
        for (t, changes) in [(0.0, vec![]), (0.1, vec![true]), (0.2, vec![false, true]), (0.3, vec![false]), (0.4, vec![])] {
            for d in changes {
                b.change(d);
            }
            frames.push(UiInput { pointer: p, primary: b, time: t, ..Default::default() });
            b.pressed = false;
            b.released = false;
        }
        let clicks: Vec<_> = open_clicks(frames).into_iter().filter(|s| s.0).map(|s| s.1).collect();
        assert_eq!(clicks, [false, true], "a click, then a double click");
        // Both buttons clicked in one frame, and a click with the wheel: a frame each
        let click = ButtonState { down: false, pressed: true, released: true };
        let both = UiInput { pointer: p, primary: click, secondary: click, time: 1.0, ..Default::default() };
        let seen = open_clicks(vec![both]);
        assert_eq!(seen.iter().map(|s| (s.0, s.2, s.3, s.4)).collect::<Vec<_>>(), [(true, false, true, false), (false, true, false, true)]);
        let wheel = UiInput { pointer: p, primary: click, wheel: vec2(0.0, -40.0), time: 1.0, ..Default::default() };
        assert_eq!(open_clicks(vec![wheel]).len(), 2);
    }

    /// Clicks waiting behind keys are timed by the frames they were given in, not those that
    /// take them: two half a second apart aren't a double click when frames then come quickly,
    /// and a double click is one when frames then come slowly.
    #[test]
    fn clicks_that_waited_are_double_clicks_by_when_they_were_given() {
        let p = Some(vec2(10.0, 10.0));
        let click = ButtonState { down: false, pressed: true, released: true };
        let keys = [Key::A, Key::B, Key::C].map(InputEvent::Key).to_vec();
        let run = |gap: f64, slow: bool| {
            let mut frames = vec![UiInput { pointer: p, events: keys.clone(), ..Default::default() }];
            frames.push(UiInput { pointer: p, primary: click, time: gap, ..Default::default() });
            frames.push(UiInput { pointer: p, primary: click, time: 2.0 * gap, ..Default::default() });
            // Slow frames after: a second apart
            if slow {
                frames.extend((3..8).map(|n| UiInput { pointer: p, time: n as f64, ..Default::default() }));
            }
            open_clicks(frames).into_iter().filter(|s| s.0).map(|s| s.1).collect::<Vec<_>>()
        };
        assert_eq!(run(0.5, false), [false, false], "half a second apart");
        assert_eq!(run(0.1, true), [false, true], "a tenth of a second apart");
    }

    /// Clicks count on only from the press right before, as GDK and Windows count them: a
    /// left click, then a right click, a press on nothing, or a press dragged off the button and
    /// let go elsewhere, then a left click within the time is two single clicks.
    #[test]
    fn a_press_between_two_clicks_makes_them_no_double_click() {
        // (2026-12-03 review: left, right, left was a double click, and a list or tree activated)
        // Between the clicks: nothing, a right click, a click on nothing, a press dragged off
        #[derive(Clone, Copy)]
        enum Between {
            Nothing,
            RightClick,
            PressOnNothing,
            DraggedOff,
        }
        let run = |between: Between| {
            let mut h = crate::Harness::new_state(
                |ui, seen: &mut Vec<bool>| {
                    let r = ui.button("Open");
                    if r.clicked() {
                        seen.push(r.double_clicked);
                    }
                    ui.add_space(100.0);
                    ui.label("empty");
                },
                Vec::new(),
            );
            let on = h.get(Role::Button, "Open").rect.center();
            let off = on + vec2(0.0, 80.0);
            h.click_at(on);
            match between {
                Between::Nothing => {}
                Between::RightClick => _ = h.right_click(Role::Button, "Open"),
                Between::PressOnNothing => _ = h.click_at(off),
                Between::DraggedOff => _ = h.drag_at(on, off, 1),
            }
            h.click_at(on);
            h.state().clone()
        };
        assert_eq!(run(Between::Nothing), [false, true], "two clicks: a double click");
        assert_eq!(run(Between::RightClick), [false, false], "a right click between");
        assert_eq!(run(Between::PressOnNothing), [false, false], "a press on nothing between");
        assert_eq!(run(Between::DraggedOff), [false, false], "a press let go elsewhere between");
    }

    /// Two quick clicks on a popup's own surface (`set_separate_popups`), given a frame each,
    /// and the same given while keys wait, run in slow frames after them: the popup's button
    /// sees the same clicks, the second a double click, timed by when they were given.
    #[test]
    fn clicks_on_a_popups_surface_are_seen_alike_alone_or_behind_keys() {
        let rect = Rect::from_min_size(Vec2::ZERO, vec2(300.0, 300.0));
        let frame = |ctx: &mut Context, i: UiInput, seen: &mut Vec<(bool, f64)>| {
            ctx.run(i, rect, |ui| {
                let mut open = true;
                crate::widgets::Dialog::new("Tools").modal(false).show(ui, &mut open, |ui| {
                    let r = ui.button("Go");
                    if r.clicked() {
                        seen.push((r.double_clicked, ui.ctx().input().click_time()));
                    }
                });
            })
        };
        let run = |behind_keys: bool| {
            let mut ctx = Context::new();
            ctx.set_separate_popups(true);
            let mut seen = Vec::new();
            frame(&mut ctx, UiInput::default(), &mut seen);
            let out = frame(&mut ctx, UiInput::default(), &mut seen);
            let dialog = out.access.find(Role::Dialog, "Tools").unwrap().id;
            let popup = ctx.memory.popup_rects.iter().find(|(id, _)| *id == dialog).unwrap().1;
            let on = Some((dialog, out.access.find(Role::Button, "Go").unwrap().rect.center() - popup.min));
            let click = ButtonState { down: false, pressed: true, released: true };
            let events = if behind_keys { vec![InputEvent::Key(Key::F13); 3] } else { Vec::new() };
            frame(&mut ctx, UiInput { popup_pointer: on, events, time: 1.0, ..Default::default() }, &mut seen);
            frame(&mut ctx, UiInput { popup_pointer: on, primary: click, time: 1.1, ..Default::default() }, &mut seen);
            frame(&mut ctx, UiInput { popup_pointer: on, primary: click, time: 1.2, ..Default::default() }, &mut seen);
            let mut t = 1.2;
            while ctx.has_held_input() {
                t += 1.0;
                frame(&mut ctx, UiInput { pointer: Some(vec2(290.0, 290.0)), time: t, ..Default::default() }, &mut seen);
            }
            (seen, t)
        };
        let (alone, _) = run(false);
        assert_eq!(alone, [(false, 1.1), (true, 1.2)]);
        let (behind, last) = run(true);
        assert_eq!(behind, alone);
        assert!(last > 2.0, "they waited");
    }

    /// Ids counted round past the last pass over images still loaded (2026-12-03: the first
    /// id given again replaced the image that had it). And a popup drawn on its own carries the
    /// images, for the renderer drawing it (2026-12-03: it had none to draw).
    #[test]
    fn image_ids_counted_round_never_replace_a_loaded_image_and_popups_carry_them() {
        let mut ctx = Context::new();
        let first = ctx.load_image(1, 1, vec![1, 2, 3, 4]).unwrap();
        assert_eq!(first.0, LOADED_IMAGE_IDS);
        ctx.next_image = u32::MAX;
        let last = ctx.load_image(1, 1, vec![5, 6, 7, 8]).unwrap();
        let next = ctx.load_image(1, 1, vec![9, 9, 9, 9]).unwrap();
        assert_eq!(last.0, u32::MAX);
        assert_eq!(next.0, LOADED_IMAGE_IDS + 1, "past the one still loaded");
        assert_eq!(ctx.images[&first.0].rgba, vec![1, 2, 3, 4]);
        ctx.set_separate_popups(true);
        let screen = Rect::from_min_size(Vec2::ZERO, crate::geom::vec2(300.0, 300.0));
        let out = ctx.run(UiInput::default(), screen, |ui| {
            let id = ui.make_id("popup");
            ui.popup_area(id, Rect::from_min_size(crate::geom::vec2(10.0, 10.0), crate::geom::vec2(50.0, 50.0)), true, |ui| {
                ui.label("Text");
                ((), Rect::from_min_size(crate::geom::vec2(10.0, 10.0), crate::geom::vec2(50.0, 50.0)))
            });
        });
        assert_eq!(out.popups.len(), 1);
        assert_eq!(out.popups[0].images.keys().copied().collect::<Vec<_>>(), vec![first.0, next.0, last.0]);
    }
}
