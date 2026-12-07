//! What `FabricArea` decides about its frames and popups, as plain functions over Fabric UI's
//! types and numbers: no GTK, so they're checked without it (the area itself, with the `gtk`
//! feature, does what they say with GTK's widgets).

use crate::input::GtkInput;
use fabric_ui::{FrameOutput, Id, PasteId, Rect, Vec2, vec2};

/// Whether a frame's input may change what the app shows (see `FabricArea::last_frame_had_input`).
#[cfg_attr(not(all(target_os = "linux", feature = "gtk")), allow(dead_code))]
pub(crate) fn had_input(input: &fabric_ui::UiInput) -> bool {
    let pressed = |b: &fabric_ui::ButtonState| b.pressed || b.released;
    !input.events.is_empty() || pressed(&input.primary) || pressed(&input.secondary) || input.wheel != Vec2::ZERO || input.other_presses > 0
}

/// After the frame `out`: the clipboard is asked for the widget `focused` after the paste
/// shortcut. With none, or when it took the shortcut as a key (a terminal's plain Ctrl+V,
/// `FrameOutput::paste_is_key`), nothing is pasted and the input waiting after it goes on.
#[cfg_attr(not(all(target_os = "linux", feature = "gtk")), allow(dead_code))]
pub(crate) fn paste_for(input: &mut GtkInput, focused: Option<Id>, out: &FrameOutput) -> Option<(PasteId, Id)> {
    let id = input.wants_paste()?;
    match focused.filter(|_| !out.paste_is_key) {
        Some(f) => Some((id, f)),
        None => {
            input.paste_reply(id, None, None, None);
            None
        }
    }
}

/// Copies rows `row` bytes long with no gaps into rows `stride` apart.
#[cfg_attr(not(all(target_os = "linux", feature = "gtk")), allow(dead_code))]
pub(crate) fn copy_rows(from: &[u8], row: usize, to: &mut [u8], stride: usize) {
    if stride == row {
        let n = from.len().min(to.len());
        to[..n].copy_from_slice(&from[..n]);
        return;
    }
    for (src, dst) in from.chunks_exact(row).zip(to.chunks_mut(stride)) {
        dst[..row].copy_from_slice(src);
    }
}

/// Where frame `out` draws, in its points: its quads within their clips (None: nothing).
#[cfg_attr(not(all(target_os = "linux", feature = "gtk")), allow(dead_code))]
pub(crate) fn drawn_bounds(out: &FrameOutput) -> Option<Rect> {
    let mut bounds: Option<Rect> = None;
    for cmd in &out.cmds {
        let quads = out.quads.get(cmd.quads.start as usize..cmd.quads.end as usize).unwrap_or_default();
        for q in quads {
            let r = Rect::from_min_max(vec2(q.rect[0], q.rect[1]), vec2(q.rect[2], q.rect[3])).intersect(&cmd.clip);
            if r.width() > 0.0 && r.height() > 0.0 {
                bounds = Some(bounds.map_or(r, |b| b.union(&r)));
            }
        }
    }
    bounds
}

/// Whether an area tries presenting its frames with the GPU on a surface of its own: only with a
/// GPU that can (not `with_device`'s), and not when `FABRIC_GTK_PRESENT` (`present`, read by the
/// area when it's made) is `cairo`.
#[cfg_attr(not(all(target_os = "linux", feature = "gtk")), allow(dead_code))]
pub(crate) fn tries_surface(gpu: bool, present: Option<&str>) -> bool {
    gpu && present != Some("cairo")
}

/// Whether GTK's draw of an area painted by cairo paints the last frame again rather than running
/// a frame: when it's GTK's paint (an Expose: something over the area drawn again) with no frame
/// asked for, and the last frame (`last`, its size in pixels) is the size the area is now. A frame
/// then would ask a popup's widget over it to draw again, which draws the area again, every
/// refresh, so an idle window would draw for ever.
#[cfg_attr(not(all(target_os = "linux", feature = "gtk")), allow(dead_code))]
pub(crate) fn paints_last_frame(expose: bool, wanted: bool, last: Option<[u32; 2]>, pixels: [u32; 2]) -> bool {
    expose && !wanted && last == Some(pixels)
}

/// A popup's own widget as shown (`FabricArea::show_popups_over`).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PopupShown {
    pub id: Id,
    /// Where it's placed in the overlay, and its size, in whole points: x, y, width, height.
    pub at: [i32; 4],
    /// Its top left in the overlay as the last frame drew it, in points (`at`, unrounded): what
    /// the UI takes the pointer on it from.
    pub drawn: Vec2,
    /// Whether it takes input: not while it fades out once closed.
    pub input: bool,
    /// Where it takes input, when only on some parts (`Ui::floating_parts`): in the widget, in
    /// whole points (x, y, width, height). None: all over.
    pub hits: Option<Vec<[i32; 4]>>,
}

/// A popup a frame drew on its own.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PopupDrawn {
    pub id: Id,
    /// In the area's points.
    pub rect: Rect,
    /// It's open: closed, it's only drawn while it fades out.
    pub open: bool,
    /// Where it takes the pointer, when only on some parts (`Context::popup_hits`), in the area's
    /// points.
    pub hits: Option<Vec<Rect>>,
}

/// What's done to one popup's widget (`plan_popups`).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PopupStep {
    /// Its place now.
    pub shown: PopupShown,
    /// It had no widget: one is made, taking input as `shown.input` says.
    pub new: bool,
    /// Its widget is moved to `shown.at`'s place, or sized to its size.
    pub moved: bool,
    pub resized: bool,
    /// Its widget starts or stops taking input (to `shown.input`), or takes it on other parts
    /// (`shown.hits`).
    pub input_changed: bool,
}

/// How a frame's popups change their widgets (`plan_popups`).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct PopupPlan {
    /// Shown before and not drawn now: their widgets go.
    pub removed: Vec<Id>,
    /// Each popup drawn, bottom to top.
    pub steps: Vec<PopupStep>,
    /// The order changed for widgets kept: every widget is raised in order.
    pub raise: bool,
    /// Popups drawn elsewhere than the frame before drew them, and how far: the pointer resting
    /// on one is elsewhere on it (`GtkInput::popup_moved`).
    pub pointer_moved: Vec<(Id, Vec2)>,
}

/// How the popups a frame drew (`drawn`, bottom to top) change the widgets `shown`, the area being
/// at `origin` in the overlay: those shown already go where the frame placed them, new ones get a
/// widget, those closed lose theirs, and one closed but drawn while it fades takes no input.
#[cfg_attr(not(all(target_os = "linux", feature = "gtk")), allow(dead_code))]
pub(crate) fn plan_popups(shown: &[PopupShown], drawn: &[PopupDrawn], origin: (i32, i32)) -> PopupPlan {
    let (ox, oy) = origin;
    let mut plan = PopupPlan { removed: shown.iter().filter(|s| !drawn.iter().any(|d| d.id == s.id)).map(|s| s.id).collect(), ..Default::default() };
    for d in drawn {
        let min = vec2(ox as f32, oy as f32) + d.rect.min;
        let at = [
            (ox as f32 + d.rect.min.x).round() as i32,
            (oy as f32 + d.rect.min.y).round() as i32,
            d.rect.width().ceil().max(1.0) as i32,
            d.rect.height().ceil().max(1.0) as i32,
        ];
        // (Each part in the widget, grown to whole points so its edges take the pointer)
        let hits = d.hits.as_ref().map(|parts| {
            parts
                .iter()
                .filter(|p| p.width() > 0.0 && p.height() > 0.0)
                .map(|p| {
                    let (x, y) = ((p.min.x - d.rect.min.x).floor(), (p.min.y - d.rect.min.y).floor());
                    [x as i32, y as i32, ((p.max.x - d.rect.min.x).ceil() - x) as i32, ((p.max.y - d.rect.min.y).ceil() - y) as i32]
                })
                .collect()
        });
        let now = PopupShown { id: d.id, at, drawn: min, input: d.open, hits };
        plan.steps.push(match shown.iter().find(|s| s.id == d.id) {
            Some(s) => {
                if min != s.drawn {
                    plan.pointer_moved.push((s.id, min - s.drawn));
                }
                PopupStep { moved: s.at[..2] != at[..2], resized: s.at[2..] != at[2..], input_changed: s.input != d.open || s.hits != now.hits, new: false, shown: now }
            }
            None => PopupStep { shown: now, new: true, moved: false, resized: false, input_changed: false },
        });
    }
    // Bottom to top as drawn: raised when that isn't the order kept (a new one is on top already)
    let order: Vec<Id> = drawn.iter().map(|d| d.id).collect();
    let kept: Vec<Id> = shown.iter().map(|s| s.id).filter(|id| order.contains(id)).collect();
    plan.raise = !order.starts_with(&kept);
    plan
}

/// Whether a press at `(x, y)` in the overlay is on a popup's widget where it takes input (one
/// fading out takes none, and one taking it on some parts only none between them: the press goes
/// through it to what's under it).
#[cfg_attr(not(all(target_os = "linux", feature = "gtk")), allow(dead_code))]
pub(crate) fn press_on_popup(shown: &[PopupShown], x: f64, y: f64) -> bool {
    let (px, py) = (x.floor() as i32, y.floor() as i32);
    let within = |r: [i32; 4], x: i32, y: i32| x >= r[0] && y >= r[1] && x < r[0] + r[2] && y < r[1] + r[3];
    shown.iter().filter(|s| s.input).any(|s| match &s.hits {
        None => within(s.at, px, py),
        Some(parts) => parts.iter().any(|p| within(*p, px - s.at[0], py - s.at[1])),
    })
}

/// Mailbox where the driver has it (never waits: frames are paced by the compositor's frame
/// callbacks), else Fifo, which every driver has.
#[cfg(target_os = "linux")]
#[cfg_attr(not(feature = "gtk"), allow(dead_code))]
pub(crate) fn present_mode(modes: &[wgpu::PresentMode]) -> wgpu::PresentMode {
    if modes.contains(&wgpu::PresentMode::Mailbox) { wgpu::PresentMode::Mailbox } else { wgpu::PresentMode::Fifo }
}

/// The alpha modes for opaque frames, and for see-through ones where there's one (premultiplied,
/// as frames are drawn).
#[cfg(target_os = "linux")]
#[cfg_attr(not(feature = "gtk"), allow(dead_code))]
pub(crate) fn alpha_modes(modes: &[wgpu::CompositeAlphaMode]) -> (wgpu::CompositeAlphaMode, Option<wgpu::CompositeAlphaMode>) {
    use wgpu::CompositeAlphaMode as A;
    let opaque = if modes.contains(&A::Opaque) { A::Opaque } else { modes.first().copied().unwrap_or(A::Auto) };
    (opaque, modes.contains(&A::PreMultiplied).then_some(A::PreMultiplied))
}

/// The clear colour premultiplied, as the offscreen renderer clears.
#[cfg(target_os = "linux")]
#[cfg_attr(not(feature = "gtk"), allow(dead_code))]
pub(crate) fn clear_color(c: fabric_ui::Color) -> wgpu::Color {
    let [r, g, b, a] = c.0;
    let a = a.clamp(0.0, 1.0) as f64;
    wgpu::Color { r: r as f64 * a, g: g as f64 * a, b: b as f64 * a, a }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::{Scroll, mask};

    /// The clipboard is asked for after the paste shortcut, for the widget focused, but not when
    /// that widget took the shortcut as a key (a terminal's Ctrl+V went to its program and the
    /// clipboard was pasted after it too), nor with nothing focused: input then goes on at once.
    #[test]
    fn the_clipboard_is_asked_for_after_the_paste_shortcut_unless_it_was_a_key() {
        use fabric_ui::InputEvent;
        let ctrl_v = |g: &mut GtkInput| {
            g.key_pressed(0xffe3, 37, 0);
            let mark = g.key_pressed(b'v' as u32, 55, mask::CONTROL);
            g.key_filtered(mark, false, Some('v'));
            g.key_released(0xffe3, mask::CONTROL);
            g.take(1.0);
        };
        let field = Id::new("field");
        let pasting = FrameOutput::default();
        let a_key = FrameOutput { paste_is_key: true, ..Default::default() };
        let mut g = GtkInput::new();
        ctrl_v(&mut g);
        assert!(paste_for(&mut g, Some(field), &pasting).is_some_and(|(_, f)| f == field), "asked for the field");
        let mut g = GtkInput::new();
        ctrl_v(&mut g);
        assert_eq!(paste_for(&mut g, Some(field), &a_key), None, "taken as a key: not asked for");
        assert!(g.wants_paste().is_none());
        // (Given up: what was typed after it comes at once, with nothing pasted)
        let mark = g.key_pressed(b'x' as u32, 53, 0);
        g.key_filtered(mark, false, Some('x'));
        assert_eq!(g.take(1.1).events, vec![InputEvent::Key(fabric_ui::Key::X), InputEvent::Text("x".into())]);
        let mut g = GtkInput::new();
        ctrl_v(&mut g);
        assert_eq!(paste_for(&mut g, None, &pasting), None, "nothing focused");
        assert!(g.wants_paste().is_none());
    }

    #[test]
    fn a_frame_has_input_with_keys_clicks_and_the_wheel_but_not_the_pointer_moving_alone() {
        let mut g = GtkInput::new();
        assert!(!had_input(&g.take(1.0)), "nothing");
        g.pointer_moved(10.0, 10.0);
        assert!(!had_input(&g.take(1.1)), "the pointer moving alone");
        g.button(1, true);
        assert!(had_input(&g.take(1.2)), "a press");
        g.button(1, false);
        assert!(had_input(&g.take(1.3)), "let go");
        g.scroll(Scroll::Down);
        assert!(had_input(&g.take(1.4)), "the wheel");
        let mark = g.key_pressed(b'a' as u32, 38, 0);
        g.key_filtered(mark, false, Some('a'));
        assert!(had_input(&g.take(1.5)), "a key");
    }

    #[test]
    fn rows_are_copied_into_a_wider_stride() {
        let from = [1, 2, 3, 4, 5, 6, 7, 8];
        let mut to = [0u8; 12];
        copy_rows(&from, 4, &mut to, 6);
        assert_eq!(to, [1, 2, 3, 4, 0, 0, 5, 6, 7, 8, 0, 0]);
        let mut same = [0u8; 8];
        copy_rows(&from, 4, &mut same, 4);
        assert_eq!(same, from);
    }

    /// A see-through area is left clear only where its frame draws: the quads within their clips.
    #[test]
    fn a_frame_draws_where_its_quads_are_within_their_clips() {
        use fabric_ui::{DrawCmd, Quad, TextureId};
        let quad = |r: [f32; 4]| Quad { rect: r, ..Default::default() };
        let clip = |r: Rect| DrawCmd { clip: r, texture: TextureId::FONT, quads: 0..0 };
        let out = FrameOutput {
            quads: vec![quad([20.0, 10.0, 50.0, 50.0]), quad([0.0, 0.0, 100.0, 100.0]), quad([5.0, 5.0, 6.0, 6.0])],
            cmds: vec![
                DrawCmd { quads: 0..1, ..clip(Rect::from_min_size(vec2(0.0, 0.0), vec2(200.0, 100.0))) },
                // (Cut to its clip)
                DrawCmd { quads: 1..2, ..clip(Rect::from_min_size(vec2(60.0, 20.0), vec2(10.0, 10.0))) },
                // (Clipped away whole)
                DrawCmd { quads: 2..3, ..clip(Rect::from_min_size(vec2(150.0, 0.0), vec2(10.0, 10.0))) },
            ],
            ..Default::default()
        };
        let r = drawn_bounds(&out).expect("it drew");
        assert_eq!((r.min, r.max), (vec2(20.0, 10.0), vec2(70.0, 50.0)));
        assert_eq!(drawn_bounds(&FrameOutput::default()), None, "nothing drawn");
    }

    /// Frames are presented on a surface of the area's own only with a GPU that can, and never
    /// with `FABRIC_GTK_PRESENT=cairo`.
    #[test]
    fn frames_go_to_a_surface_only_with_a_gpu_and_not_when_cairo_is_asked_for() {
        assert!(tries_surface(true, None));
        assert!(tries_surface(true, Some("gpu")));
        assert!(!tries_surface(true, Some("cairo")));
        assert!(!tries_surface(false, None));
    }

    /// Idle, an area painted by cairo draws no frame for GTK's paint of something over it: the
    /// last frame is painted again, unless a frame is asked for, the area is sized otherwise, or
    /// it's drawn outside GTK's paint (`gtk_widget_draw`), when a frame runs.
    #[test]
    fn an_idle_area_painted_by_cairo_paints_its_last_frame_again() {
        assert!(paints_last_frame(true, false, Some([100, 40]), [100, 40]), "idle");
        assert!(!paints_last_frame(true, true, Some([100, 40]), [100, 40]), "a frame asked for");
        assert!(!paints_last_frame(true, false, Some([100, 40]), [120, 40]), "sized otherwise");
        assert!(!paints_last_frame(true, false, None, [100, 40]), "no frame yet");
        assert!(!paints_last_frame(false, false, Some([100, 40]), [100, 40]), "drawn outside GTK's paint");
    }

    fn drawn(name: &str, rect: Rect, open: bool) -> PopupDrawn {
        PopupDrawn { id: Id::new(name), rect, open, hits: None }
    }

    /// A popup taking the pointer only on some parts of it (a floating bubble in a page-wide
    /// area, `Ui::floating_parts`) takes presses only there, in its widget: between them they go
    /// through to what's under it, and its parts moving changes where it takes them (2026-12-07:
    /// the Help bubble's widget, as wide as the page, took every click on the page).
    #[test]
    fn a_popup_taking_the_pointer_on_some_parts_lets_it_through_elsewhere() {
        let page = Rect::from_min_size(vec2(300.0, 40.0), vec2(900.0, 600.0));
        let pill = Rect::from_min_size(vec2(1100.2, 590.0), vec2(80.0, 30.6));
        let bubble = PopupDrawn { hits: Some(vec![pill]), ..drawn("help", page, true) };
        let plan = plan_popups(&[], std::slice::from_ref(&bubble), (0, 0));
        let step = &plan.steps[0];
        assert_eq!(step.shown.at, [300, 40, 900, 600], "drawn over the whole page");
        assert_eq!(step.shown.hits, Some(vec![[800, 550, 81, 31]]), "taking input on the pill, in the widget, whole");
        let shown = vec![step.shown.clone()];
        assert!(press_on_popup(&shown, 1120.0, 600.0), "on the pill");
        assert!(!press_on_popup(&shown, 600.0, 300.0), "on the page under its area: goes through");
        let moved = PopupDrawn { hits: Some(vec![pill.translate(vec2(-500.0, 0.0))]), ..bubble.clone() };
        let next = plan_popups(&shown, &[moved], (0, 0));
        assert!(next.steps[0].input_changed && !next.steps[0].moved, "dragged: it takes input where it went");
        assert!(!plan_popups(&shown, &[bubble], (0, 0)).steps[0].input_changed, "the same parts: nothing changes");
        let whole = drawn("list", page, true);
        assert_eq!(plan_popups(&[], &[whole], (0, 0)).steps[0].shown.hits, None, "a popup without parts takes it all over");
    }

    /// A popup gets a widget where the frame drew it, in the overlay (the area at `origin` in
    /// it), whole: rounded to whole points, sized up to them, never empty.
    #[test]
    fn a_popup_is_placed_whole_where_the_frame_drew_it() {
        let list = drawn("list", Rect::from_min_size(vec2(10.4, 30.0), vec2(80.2, 200.0)), true);
        let plan = plan_popups(&[], std::slice::from_ref(&list), (100, 5));
        assert!(plan.removed.is_empty());
        assert_eq!(plan.steps.len(), 1);
        let step = &plan.steps[0];
        assert!(step.new && !step.input_changed);
        assert_eq!(step.shown.at, [110, 35, 81, 200], "outside the area, where the frame put it, whole");
        assert_eq!(step.shown.drawn, vec2(110.4, 35.0));
        assert!(step.shown.input, "open, it takes input");
        let tiny = drawn("tiny", Rect::from_min_size(vec2(0.0, 0.0), vec2(0.0, 0.0)), true);
        assert_eq!(plan_popups(&[], &[tiny], (0, 0)).steps[0].shown.at[2..], [1, 1], "never empty");
    }

    /// Drawn elsewhere, a popup's widget moves, the pointer resting on it is elsewhere on it by as
    /// much, and a popup not drawn loses its widget.
    #[test]
    fn a_popup_drawn_elsewhere_moves_its_widget_and_the_pointer_on_it() {
        let first = drawn("panel", Rect::from_min_size(vec2(40.0, 40.0), vec2(200.0, 120.0)), true);
        let shown: Vec<PopupShown> = plan_popups(&[], &[first], (0, 0)).steps.into_iter().map(|s| s.shown).collect();
        let dragged = drawn("panel", Rect::from_min_size(vec2(43.5, 42.0), vec2(200.0, 120.0)), true);
        let plan = plan_popups(&shown, std::slice::from_ref(&dragged), (0, 0));
        let step = &plan.steps[0];
        assert!(!step.new && step.moved && !step.resized && !step.input_changed);
        assert_eq!(step.shown.at, [44, 42, 200, 120]);
        assert_eq!(plan.pointer_moved, vec![(Id::new("panel"), vec2(3.5, 2.0))]);
        let same = plan_popups(std::slice::from_ref(&step.shown), &[dragged], (0, 0));
        assert!(!same.steps[0].moved && same.pointer_moved.is_empty(), "drawn in the same place: nothing moves");
        let gone = plan_popups(std::slice::from_ref(&step.shown), &[], (0, 0));
        assert_eq!(gone.removed, vec![Id::new("panel")]);
        assert!(gone.steps.is_empty());
    }

    /// A popup closed is drawn while it fades out, taking no input: presses there go through it
    /// (to what's under it, which closes nothing of it), and once it's no longer drawn its widget
    /// goes.
    #[test]
    fn a_closed_popup_fades_out_taking_no_input_then_its_widget_goes() {
        let rect = Rect::from_min_size(vec2(50.0, 50.0), vec2(100.0, 60.0));
        let shown: Vec<PopupShown> = plan_popups(&[], &[drawn("dialog", rect, true)], (0, 0)).steps.into_iter().map(|s| s.shown).collect();
        assert!(press_on_popup(&shown, 60.0, 60.0), "open: a press on it is its own");
        assert!(!press_on_popup(&shown, 10.0, 10.0), "elsewhere");
        let fading = plan_popups(&shown, &[drawn("dialog", rect, false)], (0, 0));
        let step = &fading.steps[0];
        assert!(step.input_changed && !step.shown.input, "closed: it stops taking input");
        assert!(fading.removed.is_empty(), "still drawn while it fades");
        let shown = vec![step.shown.clone()];
        assert!(!press_on_popup(&shown, 60.0, 60.0), "a press goes through it");
        assert_eq!(plan_popups(&shown, &[], (0, 0)).removed, vec![Id::new("dialog")], "faded: its widget goes");
    }

    /// Popups' widgets are kept bottom to top as drawn: raised again only when the order of those
    /// kept changes (a new one is put on top already).
    #[test]
    fn popups_are_raised_only_when_their_order_changes() {
        let r = Rect::from_min_size(vec2(0.0, 0.0), vec2(10.0, 10.0));
        let shown: Vec<PopupShown> = plan_popups(&[], &[drawn("a", r, true), drawn("b", r, true)], (0, 0)).steps.into_iter().map(|s| s.shown).collect();
        assert!(!plan_popups(&shown, &[drawn("a", r, true), drawn("b", r, true)], (0, 0)).raise, "the same order");
        assert!(!plan_popups(&shown, &[drawn("a", r, true), drawn("b", r, true), drawn("c", r, true)], (0, 0)).raise, "a new one on top");
        assert!(plan_popups(&shown, &[drawn("b", r, true), drawn("a", r, true)], (0, 0)).raise, "swapped");
        assert!(plan_popups(&shown, &[drawn("c", r, true), drawn("a", r, true), drawn("b", r, true)], (0, 0)).raise, "a new one under them");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn mailbox_is_chosen_where_the_driver_has_it_and_fifo_otherwise() {
        assert_eq!(present_mode(&[wgpu::PresentMode::Fifo, wgpu::PresentMode::Mailbox]), wgpu::PresentMode::Mailbox);
        assert_eq!(present_mode(&[wgpu::PresentMode::Fifo, wgpu::PresentMode::Immediate]), wgpu::PresentMode::Fifo);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn see_through_frames_are_shown_premultiplied_where_the_driver_has_it() {
        use wgpu::CompositeAlphaMode as A;
        assert_eq!(alpha_modes(&[A::Opaque, A::PreMultiplied]), (A::Opaque, Some(A::PreMultiplied)));
        assert_eq!(alpha_modes(&[A::Opaque]), (A::Opaque, None));
        assert_eq!(alpha_modes(&[A::Inherit]), (A::Inherit, None));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_clear_colour_is_premultiplied() {
        let c = clear_color(fabric_ui::Color([1.0, 0.5, 0.0, 0.5]));
        assert_eq!((c.r, c.g, c.b, c.a), (0.5, 0.25, 0.0, 0.5));
    }
}
